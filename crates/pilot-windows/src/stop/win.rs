//! Windows implementation of the Esc-twice stop watcher.
//!
//! A low-level keyboard hook (`WH_KEYBOARD_LL`) runs on its own thread with a
//! classic message loop. The hook never swallows input: it always returns
//! `CallNextHookEx`. State is shared through `Arc` with an `AtomicBool` for the
//! stop latch, so `StopWatcher` is `Send + Sync` and `stop_requested()` can be
//! polled cheaply from any thread.
//!
//! Each hook thread keeps its watcher in a thread-local; low-level hook
//! callbacks are delivered on the thread that installed the hook, so several
//! watchers never cross-notify or double-count a tap.
//!
//! Limitation: Windows does not deliver low-level keyboard hooks input aimed at
//! elevated (Administrator) windows unless this process is elevated itself.

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows_sys::Win32::Foundation::{GetLastError, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PM_NOREMOVE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::EscTracker;
use crate::helpers::INJECTED_EXTRA_INFO;

thread_local! {
    /// Watcher owned by the current hook thread (set by `hook_thread`).
    static CURRENT: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

struct Shared {
    origin: Instant,
    tracker: Mutex<EscTracker>,
    stop: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            origin: Instant::now(),
            tracker: Mutex::new(EscTracker::default()),
            stop: AtomicBool::new(false),
        }
    }

    fn on_key_down(&self) {
        let now_ms = self.origin.elapsed().as_millis() as u64;
        let triggered = {
            let mut tracker = self
                .tracker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tracker.key_down(now_ms);
            tracker.stop_requested()
        };
        if triggered {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn on_key_up(&self) {
        let mut tracker = self
            .tracker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tracker.key_up();
    }

    fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn reset(&self) {
        let mut tracker = self
            .tracker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tracker.reset();
        self.stop.store(false, Ordering::SeqCst);
    }
}

/// Watches for two Esc taps within one second.
///
/// Start it explicitly from the client/CLI; `WindowsExecutor` never does this
/// on its own. Dropping the watcher unhooks the keyboard hook and joins its
/// thread.
pub struct StopWatcher {
    shared: Arc<Shared>,
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl StopWatcher {
    /// Install the low-level keyboard hook on its own message-loop thread.
    /// Returns an error when the hook cannot be installed; callers can keep
    /// running without it.
    pub fn start() -> Result<StopWatcher, String> {
        let shared = Arc::new(Shared::new());
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let thread_shared = Arc::clone(&shared);
        let join = thread::Builder::new()
            .name("pilot-esc-watcher".to_string())
            .spawn(move || hook_thread(thread_shared, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno sledovače Esc: {e}"))?;
        let thread_id = match ready_rx.recv() {
            Ok(Ok(id)) => id,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno sledovače Esc se neočekávaně ukončilo".to_string());
            }
        };
        Ok(StopWatcher {
            shared,
            thread_id,
            join: Some(join),
        })
    }

    /// True once Esc was tapped twice within one second; stays true until
    /// [`StopWatcher::reset`] is called.
    pub fn stop_requested(&self) -> bool {
        self.shared.stop_requested()
    }

    /// Clear the stop latch and forget any half-finished Esc tap.
    pub fn reset(&self) {
        self.shared.reset();
    }
}

impl Drop for StopWatcher {
    fn drop(&mut self) {
        // Posting WM_QUIT to our hook thread's queue (created before `start`
        // returned) makes its GetMessageW loop exit, which unhooks and joins.
        // SAFETY: the thread id belongs to the hook thread; a failure (already
        // exited) is harmless.
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(join) = self.join.take() {
            if join.thread().id() != thread::current().id() {
                let _ = join.join();
            }
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        // SAFETY: for HC_ACTION (code >= 0) Windows passes a live
        // KBDLLHOOKSTRUCT pointer in lparam. We only read it.
        let kb = *(lparam as *const KBDLLHOOKSTRUCT);
        let injected = (kb.flags & LLKHF_INJECTED) != 0 || kb.dwExtraInfo == INJECTED_EXTRA_INFO;
        if !injected && kb.vkCode == VK_ESCAPE as u32 {
            let event = wparam as u32;
            let is_down = event == WM_KEYDOWN || event == WM_SYSKEYDOWN;
            let is_up = event == WM_KEYUP || event == WM_SYSKEYUP;
            if is_down || is_up {
                CURRENT.with(|cell| {
                    if let Some(shared) = cell.borrow().as_ref() {
                        if is_down {
                            shared.on_key_down();
                        } else {
                            shared.on_key_up();
                        }
                    }
                });
            }
        }
    }
    // Never swallow input: always chain to the next hook.
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

fn hook_thread(shared: Arc<Shared>, ready_tx: Sender<Result<u32, String>>) {
    // SAFETY: hMod = module handle of this executable; the callback lives in
    // this module. dwThreadId = 0 installs a global low-level hook.
    let hook = unsafe {
        let module = GetModuleHandleW(null());
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0)
    };
    if hook.is_null() {
        // SAFETY: GetLastError has no preconditions.
        let err = unsafe { GetLastError() };
        let _ = ready_tx.send(Err(format!(
            "nelze nainstalovat sledovač Esc (chyba Win32 {err})"
        )));
        return;
    }
    CURRENT.with(|cell| *cell.borrow_mut() = Some(Arc::clone(&shared)));

    // Force creation of this thread's message queue before reporting ready, so
    // `PostThreadMessageW(WM_QUIT)` in Drop can never race the first GetMessage.
    let mut msg = MSG::default();
    // SAFETY: valid MSG buffer on the current thread; PM_NOREMOVE creates the
    // queue without removing anything.
    unsafe {
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
    }
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    if ready_tx.send(Ok(thread_id)).is_err() {
        // Spawner disappeared before receiving readiness; clean up.
        CURRENT.with(|cell| *cell.borrow_mut() = None);
        // SAFETY: `hook` is the live hook installed above.
        unsafe {
            UnhookWindowsHookEx(hook);
        }
        return;
    }
    drop(ready_tx);

    // SAFETY: standard Win32 message loop on the thread that installed the
    // hook; low-level hook callbacks are delivered while messages are pumped.
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Unhook before the thread exits so the OS never calls back into an
    // unloaded/ended thread context.
    // SAFETY: `hook` is still installed and belongs to this thread.
    unsafe {
        UnhookWindowsHookEx(hook);
    }
    CURRENT.with(|cell| *cell.borrow_mut() = None);
}

// Sanity check that the KBDLLHOOKSTRUCT layout we read in the hook matches
// the Win32 structure (vkCode + scanCode + flags + time + dwExtraInfo).
const _: () = assert!(size_of::<KBDLLHOOKSTRUCT>() >= 20);
