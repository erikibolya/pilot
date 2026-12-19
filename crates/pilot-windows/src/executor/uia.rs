//! Best-effort Windows UI Automation client used by `WindowsExecutor`.
//!
//! The executor stores only plain, `Send` snapshot data — never COM interface
//! pointers. Every UIA operation initializes COM on the calling thread,
//! creates a fresh `IUIAutomation` instance, does its work and releases
//! everything (including `CoUninitialize`) before returning, so the executor
//! can safely move between threads.
//!
//! Snapshots are taken on a short-lived worker thread with a hard deadline so
//! a slow or hung accessibility provider cannot freeze the client. Element
//! commands re-walk the foreground window to the same filtered position and
//! verify the element's runtime id (plus control type and password flag)
//! before acting, so a stale `#N` table never clicks the wrong control.

use std::ffi::c_void;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{IUnknown, BSTR};
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
    IUIAutomationTreeWalker, IUIAutomationValuePattern, UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_ExpandCollapsePatternId, UIA_HyperlinkControlTypeId,
    UIA_InvokePatternId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
    UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Maximum number of elements returned by one snapshot.
pub const MAX_ELEMENTS: usize = 70;
/// Maximum tree depth descended below the foreground window.
const MAX_DEPTH: usize = 7;
/// Maximum raw control-view nodes inspected per walk.
const MAX_VISITED: usize = 600;
/// Soft time budget for the walk on its worker thread.
const SOFT_BUDGET: Duration = Duration::from_millis(1400);
/// Hard deadline for the caller waiting for the walker thread.
const HARD_BUDGET: Duration = Duration::from_millis(1650);
/// Names are trimmed, whitespace-collapsed and truncated to this many chars.
pub const MAX_NAME_CHARS: usize = 60;

/// Control types exposed to the brain, with Czech role labels. Pure container
/// panes, windows, plain text runs and similar noise are intentionally absent.
const ROLE_TABLE: [(i32, &str); 10] = [
    (UIA_ButtonControlTypeId.0, "tlačítko"),
    (UIA_EditControlTypeId.0, "textové pole"),
    (UIA_DocumentControlTypeId.0, "dokument"),
    (UIA_CheckBoxControlTypeId.0, "zaškrtávací políčko"),
    (UIA_RadioButtonControlTypeId.0, "přepínač"),
    (UIA_ComboBoxControlTypeId.0, "rozbalovací seznam"),
    (UIA_MenuItemControlTypeId.0, "položka nabídky"),
    (UIA_TabItemControlTypeId.0, "záložka"),
    (UIA_ListItemControlTypeId.0, "položka seznamu"),
    (UIA_HyperlinkControlTypeId.0, "odkaz"),
];

/// Bounding rectangle of an element in virtual-screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ElementRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ElementRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_valid(&self) -> bool {
        self.width() > 0 && self.height() > 0
    }

    /// Centre point of a non-empty rectangle, used for guide marks.
    pub fn center(&self) -> Option<(i32, i32)> {
        if self.is_valid() {
            Some((self.left + self.width() / 2, self.top + self.height() / 2))
        } else {
            None
        }
    }
}

/// One element kept in the executor's snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub index: u32,
    /// Trimmed, whitespace-collapsed and shortened display name.
    pub name: String,
    /// Czech role label (see [`role_for_control_type`]).
    pub role: String,
    /// Raw UIA control type id, used to validate identity.
    pub control_type: i32,
    pub is_password: bool,
    /// UIA runtime id of the element; empty when the provider has none.
    pub runtime_id: Vec<i32>,
    /// Bounding rectangle on screen when the snapshot was taken.
    pub rect: Option<ElementRect>,
}

/// Snapshot of the foreground window's control view, owned by the executor.
#[derive(Debug, Clone, Default)]
pub struct ElementSnapshot {
    /// Foreground window handle (`HWND` as `isize`) the snapshot was taken for.
    pub hwnd: isize,
    pub entries: Vec<SnapshotEntry>,
}

impl ElementSnapshot {
    /// Look up a 1-based element index.
    pub fn get(&self, index: u32) -> Option<&SnapshotEntry> {
        self.entries.iter().find(|entry| entry.index == index)
    }
}

/// How a targeted `type #N "..."` was carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeMethod {
    /// `IUIAutomationValuePattern::SetValue` succeeded.
    ValuePattern,
    /// The element was focused; the caller must type with `SendInput`.
    SendInput,
}

// ---------------------------------------------------------------------------
// Pure helpers (unit tested without COM)
// ---------------------------------------------------------------------------

/// Czech role label for a UIA control type id, or `None` when the type is not
/// worth listing (containers, windows, plain text, ...).
pub fn role_for_control_type(control_type: i32) -> Option<&'static str> {
    ROLE_TABLE
        .iter()
        .find(|(id, _)| *id == control_type)
        .map(|(_, role)| *role)
}

/// Trim and collapse whitespace, then shorten to `max_chars` characters with a
/// trailing ellipsis. Never splits a UTF-16 surrogate pair or a char boundary.
pub fn shorten_name(raw: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = collapsed.chars().take(max_chars - 1).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// Decide whether a control belongs in the element table and build its display
/// name. Requires a supported control type, a non-empty name and an on-screen
/// element.
pub fn classify(
    control_type: i32,
    raw_name: &str,
    is_offscreen: bool,
) -> Option<(&'static str, String)> {
    if is_offscreen {
        return None;
    }
    let role = role_for_control_type(control_type)?;
    let name = shorten_name(raw_name, MAX_NAME_CHARS);
    if name.is_empty() {
        return None;
    }
    Some((role, name))
}

/// Compare the stored identity of an element with a freshly read one.
///
/// Runtime ids are authoritative when both sides have one; otherwise we fall
/// back to comparing the display names (control type and password flag are
/// checked separately by the caller).
pub fn same_identity(
    stored_id: &[i32],
    fresh_id: &[i32],
    stored_name: &str,
    fresh_name: &str,
) -> bool {
    if !stored_id.is_empty() && !fresh_id.is_empty() {
        stored_id == fresh_id
    } else {
        stored_name == fresh_name
    }
}

/// Error used whenever `#index` no longer maps to the snapshotted element.
pub fn stale_error(index: u32) -> String {
    format!("Prvek #{index} už na obrazovce není nebo se změnil.")
}

/// Error used for password fields; Pilot never operates on them.
pub fn password_error(index: u32) -> String {
    format!("Prvek #{index} je pole s heslem; Pilot do zabezpečeného pole nezasahuje.")
}

/// Error used when a snapshotted element has no usable on-screen bounds for
/// pointing (for example the provider returned an empty rectangle).
pub fn missing_rect_error(index: u32) -> String {
    format!("Prvek #{index} nemá v aktuálním snímku obrazovky určenou polohu.")
}

// ---------------------------------------------------------------------------
// COM lifetime
// ---------------------------------------------------------------------------

/// Balances `CoInitializeEx` / `CoUninitialize` on the current thread.
struct ComGuard {
    should_uninitialize: bool,
}

impl ComGuard {
    fn enter() -> Result<Self, String> {
        // SAFETY: CoInitializeEx may be called any number of times per thread;
        // every successful call (S_OK or S_FALSE) is balanced in Drop below.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Ok(Self {
                should_uninitialize: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // The thread already has a COM apartment (for example an STA
            // created by the host); COM is usable, but we must not uninitialize it.
            Ok(Self {
                should_uninitialize: false,
            })
        } else {
            Err(format!(
                "nelze inicializovat COM pro UI Automation (HRESULT {:#010x})",
                hr.0 as u32
            ))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninitialize {
            // SAFETY: balances the successful CoInitializeEx from `enter`.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn create_automation() -> Result<IUIAutomation, String> {
    // SAFETY: COM is initialized by the caller's ComGuard; CUIAutomation is the
    // registered in-process UI Automation class.
    unsafe { CoCreateInstance(&CUIAutomation, None::<&IUnknown>, CLSCTX_INPROC_SERVER) }
        .map_err(|err| format!("UI Automation není dostupné: {err}"))
}

// ---------------------------------------------------------------------------
// Element property readers
// ---------------------------------------------------------------------------

fn bstr_to_string(value: &BSTR) -> String {
    String::from_utf16_lossy(value)
}

fn runtime_id_of(element: &IUIAutomationElement) -> Vec<i32> {
    // SAFETY: GetRuntimeId returns a caller-owned SAFEARRAY of VT_I4 values
    // which is destroyed with SafeArrayDestroy before returning.
    let Ok(psa) = (unsafe { element.GetRuntimeId() }) else {
        return Vec::new();
    };
    if psa.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bounds = unsafe { (SafeArrayGetLBound(psa, 1), SafeArrayGetUBound(psa, 1)) };
    if let (Ok(lower), Ok(upper)) = bounds {
        let mut index = lower;
        while index <= upper && out.len() < 64 {
            let mut value: i32 = 0;
            let result = unsafe {
                SafeArrayGetElement(psa, &index, (&mut value as *mut i32).cast::<c_void>())
            };
            if result.is_ok() {
                out.push(value);
            } else {
                break;
            }
            index += 1;
        }
    }
    // SAFETY: `psa` is still owned by us and not used afterwards.
    let _ = unsafe { SafeArrayDestroy(psa) };
    out
}

struct ElementMeta {
    name: String,
    role: &'static str,
    control_type: i32,
    is_password: bool,
    rect: Option<ElementRect>,
}

fn read_meta(element: &IUIAutomationElement) -> Option<ElementMeta> {
    // SAFETY: read-only property calls on a live element.
    let control_type = unsafe { element.CurrentControlType() }.ok()?.0;
    if role_for_control_type(control_type).is_none() {
        return None;
    }
    let is_offscreen = unsafe { element.CurrentIsOffscreen() }
        .map(|value| value.as_bool())
        .unwrap_or(false);
    if is_offscreen {
        return None;
    }
    let raw_name = unsafe { element.CurrentName() }.ok()?;
    let raw_name = bstr_to_string(&raw_name);
    let (role, name) = classify(control_type, &raw_name, false)?;
    let is_password = unsafe { element.CurrentIsPassword() }
        .map(|value| value.as_bool())
        .unwrap_or(false);
    // SAFETY: read-only property call on a live element.
    let rect = unsafe { element.CurrentBoundingRectangle() }
        .ok()
        .map(|rc| ElementRect {
            left: rc.left,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        })
        .filter(ElementRect::is_valid);
    Some(ElementMeta {
        name,
        role,
        control_type,
        is_password,
        rect,
    })
}

// ---------------------------------------------------------------------------
// Tree walking
// ---------------------------------------------------------------------------

/// Read the first child (`first_child == true`) or next sibling of `element`,
/// treating "no such element" errors as `None`.
fn child_element(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    first_child: bool,
) -> Option<IUIAutomationElement> {
    // SAFETY: COM calls on live walker and element pointers.
    let result = unsafe {
        if first_child {
            walker.GetFirstChildElement(element)
        } else {
            walker.GetNextSiblingElement(element)
        }
    };
    result.ok()
}

/// Pre-order depth-first walk of the control view below `root`, emitting kept
/// elements until the element cap, node cap or soft deadline is hit, or until
/// `emit` returns `false`.
fn walk_and_emit(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    emit: &mut dyn FnMut(SnapshotEntry) -> bool,
) -> Result<(), String> {
    // SAFETY: `automation` is a live IUIAutomation instance.
    let walker = unsafe { automation.ControlViewWalker() }
        .map_err(|err| format!("UI Automation: nelze otevřít strom prvků: {err}"))?;
    let deadline = Instant::now() + SOFT_BUDGET;
    let mut stack: Vec<(IUIAutomationElement, usize)> = Vec::new();
    if let Some(first) = child_element(&walker, root, true) {
        stack.push((first, 1));
    }
    let mut visited = 0usize;
    let mut kept = 0u32;
    while let Some((element, depth)) = stack.pop() {
        if visited >= MAX_VISITED || kept as usize >= MAX_ELEMENTS || Instant::now() >= deadline {
            break;
        }
        visited += 1;
        if let Some(meta) = read_meta(&element) {
            kept += 1;
            let entry = SnapshotEntry {
                index: kept,
                name: meta.name,
                role: meta.role.to_string(),
                control_type: meta.control_type,
                is_password: meta.is_password,
                runtime_id: runtime_id_of(&element),
                rect: meta.rect,
            };
            if !emit(entry) {
                break;
            }
        }
        // Push the sibling first so the child is popped next (pre-order DFS).
        if depth < MAX_DEPTH {
            if let Some(child) = child_element(&walker, &element, true) {
                stack.push((child, depth + 1));
            }
        }
        if let Some(sibling) = child_element(&walker, &element, false) {
            stack.push((sibling, depth));
        }
    }
    Ok(())
}

fn walk_foreground(
    hwnd_value: isize,
    emit: &mut dyn FnMut(SnapshotEntry) -> bool,
) -> Result<(), String> {
    let _com = ComGuard::enter()?;
    let automation = create_automation()?;
    let hwnd = HWND(hwnd_value as *mut c_void);
    // SAFETY: the handle came from GetForegroundWindow; if it vanished in the
    // meantime ElementFromHandle simply fails with an error.
    let root = unsafe { automation.ElementFromHandle(hwnd) }
        .map_err(|err| format!("UI Automation: nelze získat okno: {err}"))?;
    walk_and_emit(&automation, &root, emit)
}

/// Take a snapshot of the current foreground window's actionable controls.
///
/// Read-only and safe to call in any mode. Returns an empty snapshot when
/// there is no foreground window or UI Automation is unavailable. The walk
/// runs on a detached worker thread bounded by [`HARD_BUDGET`], so a hung
/// provider cannot block the caller beyond that deadline.
pub fn snapshot_foreground() -> ElementSnapshot {
    // SAFETY: GetForegroundWindow has no preconditions.
    let fg = unsafe { GetForegroundWindow() };
    let hwnd_value = fg.0 as isize;
    if hwnd_value == 0 {
        return ElementSnapshot::default();
    }

    let (tx, rx) = mpsc::channel::<SnapshotEntry>();
    let worker = thread::Builder::new()
        .name("pilot-uia-snapshot".to_string())
        .spawn(move || {
            let mut emit = |entry: SnapshotEntry| tx.send(entry).is_ok();
            let _ = walk_foreground(hwnd_value, &mut emit);
        });

    let mut entries = Vec::new();
    match worker {
        Ok(_detached) => {
            let deadline = Instant::now() + HARD_BUDGET;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match rx.recv_timeout(deadline - now) {
                    Ok(entry) => {
                        entries.push(entry);
                        if entries.len() >= MAX_ELEMENTS {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            // Dropping `rx` here makes the worker stop at its next emit; if it
            // is stuck in a provider call it exits as soon as that call returns.
        }
        Err(_) => {
            // Thread creation failed (extremely rare): walk synchronously,
            // still bounded by the soft budget.
            let mut emit = |entry: SnapshotEntry| {
                entries.push(entry);
                entries.len() < MAX_ELEMENTS
            };
            let _ = walk_foreground(hwnd_value, &mut emit);
        }
    }
    ElementSnapshot {
        hwnd: hwnd_value,
        entries,
    }
}

/// Walk the foreground window again and return the `target_index`-th kept
/// element together with its freshly read metadata.
fn find_kept_element(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    target_index: u32,
) -> Option<(IUIAutomationElement, ElementMeta)> {
    // SAFETY: `automation` is a live IUIAutomation instance.
    let walker = unsafe { automation.ControlViewWalker() }.ok()?;
    let deadline = Instant::now() + SOFT_BUDGET;
    let mut stack: Vec<(IUIAutomationElement, usize)> = Vec::new();
    if let Some(first) = child_element(&walker, root, true) {
        stack.push((first, 1));
    }
    let mut visited = 0usize;
    let mut kept = 0u32;
    while let Some((element, depth)) = stack.pop() {
        if visited >= MAX_VISITED || kept >= target_index || Instant::now() >= deadline {
            return None;
        }
        visited += 1;
        if let Some(meta) = read_meta(&element) {
            kept += 1;
            if kept == target_index {
                return Some((element, meta));
            }
        }
        if depth < MAX_DEPTH {
            if let Some(child) = child_element(&walker, &element, true) {
                stack.push((child, depth + 1));
            }
        }
        if let Some(sibling) = child_element(&walker, &element, false) {
            stack.push((sibling, depth));
        }
    }
    None
}

/// Re-locate `entry` on the current foreground window and verify it is still
/// the same control. Any mismatch is reported as a stale-table error.
fn resolve_element(
    automation: &IUIAutomation,
    snapshot: &ElementSnapshot,
    entry: &SnapshotEntry,
) -> Result<IUIAutomationElement, String> {
    // SAFETY: GetForegroundWindow has no preconditions.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || fg.0 as isize != snapshot.hwnd {
        return Err(stale_error(entry.index));
    }
    // SAFETY: `fg` is a live foreground window handle.
    let root = unsafe { automation.ElementFromHandle(fg) }.map_err(|_| stale_error(entry.index))?;
    let Some((element, meta)) = find_kept_element(automation, &root, entry.index) else {
        return Err(stale_error(entry.index));
    };
    if meta.control_type != entry.control_type || meta.is_password != entry.is_password {
        return Err(stale_error(entry.index));
    }
    let fresh_id = runtime_id_of(&element);
    if !same_identity(&entry.runtime_id, &fresh_id, &entry.name, &meta.name) {
        return Err(stale_error(entry.index));
    }
    Ok(element)
}

/// Common wrapper for element commands: initializes COM, resolves the stored
/// `#index` to a fresh element, refuses password fields and runs `action`.
fn run_with_element<R>(
    snapshot: &ElementSnapshot,
    entry: &SnapshotEntry,
    action: impl FnOnce(&IUIAutomationElement) -> Result<R, String>,
) -> Result<R, String> {
    let _com = ComGuard::enter()?;
    let automation = create_automation()?;
    let element = resolve_element(&automation, snapshot, entry)?;
    // Re-check the live password flag, not just the snapshotted one.
    let is_password = unsafe { element.CurrentIsPassword() }
        .map(|value| value.as_bool())
        .unwrap_or(false);
    if is_password || entry.is_password {
        return Err(password_error(entry.index));
    }
    action(&element)
}

// ---------------------------------------------------------------------------
// Element commands
// ---------------------------------------------------------------------------

/// Press/activate an element: Invoke, Toggle, SelectionItem.Select or
/// ExpandCollapse.Expand, in that order.
pub fn press_element(snapshot: &ElementSnapshot, entry: &SnapshotEntry) -> Result<(), String> {
    run_with_element(snapshot, entry, |element| {
        // SAFETY: pattern calls on a live element; unavailable patterns simply
        // fail pattern lookup and we try the next one.
        if let Ok(pattern) = unsafe {
            element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        } {
            if unsafe { pattern.Invoke() }.is_ok() {
                return Ok(());
            }
        }
        if let Ok(pattern) = unsafe {
            element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        } {
            if unsafe { pattern.Toggle() }.is_ok() {
                return Ok(());
            }
        }
        if let Ok(pattern) = unsafe {
            element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                UIA_SelectionItemPatternId,
            )
        } {
            if unsafe { pattern.Select() }.is_ok() {
                return Ok(());
            }
        }
        if let Ok(pattern) = unsafe {
            element.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                UIA_ExpandCollapsePatternId,
            )
        } {
            if unsafe { pattern.Expand() }.is_ok() {
                return Ok(());
            }
        }
        Err(format!(
            "Prvek #{} ({}) nelze stisknout: nemá dostupný žádný vhodný vzor UI Automation (Invoke, Toggle, SelectionItem, ExpandCollapse).",
            entry.index, entry.name
        ))
    })
}

/// Move keyboard focus to an element.
pub fn focus_element(snapshot: &ElementSnapshot, entry: &SnapshotEntry) -> Result<(), String> {
    run_with_element(snapshot, entry, |element| {
        // SAFETY: SetFocus on a live element.
        unsafe { element.SetFocus() }.map_err(|err| {
            format!(
                "Prvek #{} ({}) nelze zaměřit: {err}",
                entry.index, entry.name
            )
        })
    })
}

/// Set the value of an element. Prefers `IUIAutomationValuePattern::SetValue`
/// (when not read-only); otherwise focuses the element and reports
/// [`TypeMethod::SendInput`] so the caller can type with `SendInput`.
pub fn type_into_element(
    snapshot: &ElementSnapshot,
    entry: &SnapshotEntry,
    text: &str,
) -> Result<TypeMethod, String> {
    run_with_element(snapshot, entry, |element| {
        // SAFETY: pattern call on a live element; read-only or failed SetValue
        // falls through to focusing + SendInput.
        if let Ok(pattern) =
            unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
        {
            let read_only = unsafe { pattern.CurrentIsReadOnly() }
                .map(|value| value.as_bool())
                .unwrap_or(false);
            if !read_only {
                let value = BSTR::from(text);
                if unsafe { pattern.SetValue(&value) }.is_ok() {
                    return Ok(TypeMethod::ValuePattern);
                }
            }
        }
        // SAFETY: SetFocus on a live element.
        unsafe { element.SetFocus() }.map_err(|err| {
            format!(
                "Prvek #{} ({}) nelze zaměřit pro psaní: {err}",
                entry.index, entry.name
            )
        })?;
        Ok(TypeMethod::SendInput)
    })
}

/// True when the focused UI Automation element is a password field. Any
/// failure (no focus, COM/UIA unavailable) reports `false`.
pub fn is_secure_focus() -> bool {
    let Ok(_com) = ComGuard::enter() else {
        return false;
    };
    let Ok(automation) = create_automation() else {
        return false;
    };
    // SAFETY: read-only UIA call.
    let Ok(focused) = (unsafe { automation.GetFocusedElement() }) else {
        return false;
    };
    // SAFETY: read-only property call on a live element.
    unsafe { focused.CurrentIsPassword() }
        .map(|value| value.as_bool())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Accessibility::{
        UIA_PaneControlTypeId, UIA_TextControlTypeId, UIA_WindowControlTypeId,
    };

    #[test]
    fn role_table_covers_actionable_controls_only() {
        assert_eq!(
            role_for_control_type(UIA_ButtonControlTypeId.0),
            Some("tlačítko")
        );
        assert_eq!(
            role_for_control_type(UIA_EditControlTypeId.0),
            Some("textové pole")
        );
        assert_eq!(
            role_for_control_type(UIA_DocumentControlTypeId.0),
            Some("dokument")
        );
        assert_eq!(
            role_for_control_type(UIA_CheckBoxControlTypeId.0),
            Some("zaškrtávací políčko")
        );
        assert_eq!(
            role_for_control_type(UIA_RadioButtonControlTypeId.0),
            Some("přepínač")
        );
        assert_eq!(
            role_for_control_type(UIA_ComboBoxControlTypeId.0),
            Some("rozbalovací seznam")
        );
        assert_eq!(
            role_for_control_type(UIA_MenuItemControlTypeId.0),
            Some("položka nabídky")
        );
        assert_eq!(
            role_for_control_type(UIA_TabItemControlTypeId.0),
            Some("záložka")
        );
        assert_eq!(
            role_for_control_type(UIA_ListItemControlTypeId.0),
            Some("položka seznamu")
        );
        assert_eq!(
            role_for_control_type(UIA_HyperlinkControlTypeId.0),
            Some("odkaz")
        );
        // Containers, windows and plain text are skipped.
        assert_eq!(role_for_control_type(UIA_PaneControlTypeId.0), None);
        assert_eq!(role_for_control_type(UIA_WindowControlTypeId.0), None);
        assert_eq!(role_for_control_type(UIA_TextControlTypeId.0), None);
        assert_eq!(role_for_control_type(0), None);
        assert_eq!(role_for_control_type(12345), None);
    }

    #[test]
    fn names_are_trimmed_collapsed_and_shortened() {
        assert_eq!(shorten_name("  Uložit   změny \n", 60), "Uložit změny");
        assert_eq!(
            shorten_name("Příliš\tžluťoučký\nkůň", 60),
            "Příliš žluťoučký kůň"
        );
        assert_eq!(shorten_name("", 60), "");
        assert_eq!(shorten_name("   \r\n\t ", 60), "");

        // Short enough: unchanged.
        assert_eq!(shorten_name("Tlačítko OK", 60), "Tlačítko OK");
        // Exactly at the limit: unchanged.
        let exact = "a".repeat(60);
        assert_eq!(shorten_name(&exact, 60), exact);

        // Longer: truncated to max chars including the ellipsis.
        let long = "ě".repeat(100);
        let short = shorten_name(&long, MAX_NAME_CHARS);
        assert_eq!(short.chars().count(), MAX_NAME_CHARS);
        assert!(short.ends_with('…'));
        assert!(short.chars().take(MAX_NAME_CHARS - 1).all(|c| c == 'ě'));

        // Custom small limits never panic or split characters.
        assert_eq!(shorten_name("čau", 0), "");
        assert_eq!(shorten_name("čau", 1), "…");
        assert_eq!(shorten_name("čau", 2), "č…");
        assert_eq!(shorten_name("čau", 3), "čau");
        assert_eq!(shorten_name("čau", 4), "čau");

        // Trailing space before the cut is not kept before the ellipsis.
        assert_eq!(shorten_name("abc def ghij", 5), "abc…");
        // Emoji (two UTF-16 units) are treated as one character and never split.
        let emoji = shorten_name("😀😀😀😀", 3);
        assert_eq!(emoji, "😀😀…");
    }

    #[test]
    fn classify_filters_containers_offscreen_and_empty_names() {
        // Normal button with Czech name.
        let (role, name) = classify(UIA_ButtonControlTypeId.0, "  Uložit  ", false).unwrap();
        assert_eq!(role, "tlačítko");
        assert_eq!(name, "Uložit");
        // Edit with whitespace-only name is skipped.
        assert!(classify(UIA_EditControlTypeId.0, "  \t\n", false).is_none());
        // Offscreen elements are skipped even with a good name.
        assert!(classify(UIA_ButtonControlTypeId.0, "Uložit", true).is_none());
        // Containers and unsupported types are skipped.
        assert!(classify(UIA_PaneControlTypeId.0, "Panel", false).is_none());
        assert!(classify(UIA_WindowControlTypeId.0, "Okno", false).is_none());
        assert!(classify(UIA_TextControlTypeId.0, "Nějaký text", false).is_none());
        // Long names are shortened to MAX_NAME_CHARS.
        let (_, long) = classify(UIA_ButtonControlTypeId.0, &"x".repeat(200), false).unwrap();
        assert_eq!(long.chars().count(), MAX_NAME_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn identity_prefers_runtime_id_and_falls_back_to_name() {
        assert!(same_identity(&[42, 7], &[42, 7], "Uložit", "Uložit jinak"));
        assert!(!same_identity(&[42, 7], &[42, 8], "Uložit", "Uložit"));
        // One or both runtime ids missing -> compare names.
        assert!(same_identity(&[], &[], "Zavřít", "Zavřít"));
        assert!(!same_identity(&[], &[], "Zavřít", "Otevřít"));
        assert!(same_identity(&[1, 2], &[], "Zavřít", "Zavřít"));
        assert!(!same_identity(&[1, 2], &[], "Zavřít", "Otevřít"));
    }

    #[test]
    fn error_messages_are_clear_czech() {
        assert_eq!(
            stale_error(4),
            "Prvek #4 už na obrazovce není nebo se změnil."
        );
        let msg = password_error(2);
        assert!(msg.contains("#2"), "{msg}");
        assert!(msg.contains("heslem"), "{msg}");
    }

    #[test]
    fn snapshot_lookup_is_one_based() {
        let snapshot = ElementSnapshot {
            hwnd: 0,
            entries: vec![
                SnapshotEntry {
                    index: 1,
                    name: "Uložit".to_string(),
                    role: "tlačítko".to_string(),
                    control_type: UIA_ButtonControlTypeId.0,
                    is_password: false,
                    runtime_id: vec![1, 2],
                    rect: Some(ElementRect {
                        left: 100,
                        top: 200,
                        right: 180,
                        bottom: 232,
                    }),
                },
                SnapshotEntry {
                    index: 2,
                    name: "Heslo".to_string(),
                    role: "textové pole".to_string(),
                    control_type: UIA_EditControlTypeId.0,
                    is_password: true,
                    runtime_id: vec![1, 3],
                    rect: None,
                },
            ],
        };
        assert_eq!(snapshot.get(0), None);
        assert_eq!(snapshot.get(1).map(|e| e.name.as_str()), Some("Uložit"));
        assert!(snapshot.get(2).unwrap().is_password);
        assert_eq!(snapshot.get(3), None);
        assert_eq!(
            snapshot.get(1).unwrap().rect.unwrap().center(),
            Some((140, 216))
        );
    }

    #[test]
    fn element_rect_center_requires_positive_bounds() {
        let rect = ElementRect {
            left: 10,
            top: 20,
            right: 110,
            bottom: 60,
        };
        assert_eq!(rect.width(), 100);
        assert_eq!(rect.height(), 40);
        assert!(rect.is_valid());
        assert_eq!(rect.center(), Some((60, 40)));
        for invalid in [
            ElementRect {
                left: 10,
                top: 10,
                right: 10,
                bottom: 20,
            },
            ElementRect {
                left: 10,
                top: 10,
                right: 20,
                bottom: 10,
            },
            ElementRect {
                left: 30,
                top: 30,
                right: 10,
                bottom: 10,
            },
        ] {
            assert!(!invalid.is_valid());
            assert_eq!(invalid.center(), None);
        }
        let msg = missing_rect_error(7);
        assert!(msg.contains("#7"), "{msg}");
        assert!(msg.contains("polohu"), "{msg}");
    }
}
