use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_A, VK_LSHIFT, VK_LWIN, VK_RSHIFT, VK_RWIN, VK_S, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::logger::{log_error, log_info};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    NormalCapture,
    BatchCapture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookDecision {
    PassThrough,
    SuppressOnly,
    SuppressAndTrigger(TriggerKind),
}

/// Tracks only the modifier and configured trigger key states (`Win+Shift+S` / `Win+Shift+A`).
/// Never records or stores unrelated keystrokes.
#[derive(Debug, Default)]
pub struct HotkeyTracker {
    win_down: bool,
    shift_down: bool,
    s_suppressed: bool,
    a_suppressed: bool,
    pub intercept_s: bool,
    pub intercept_a: bool,
}

impl HotkeyTracker {
    pub fn new(intercept_s: bool, intercept_a: bool) -> Self {
        Self {
            win_down: false,
            shift_down: false,
            s_suppressed: false,
            a_suppressed: false,
            intercept_s,
            intercept_a,
        }
    }

    pub fn clear_suppressed(&mut self) {
        self.s_suppressed = false;
        self.a_suppressed = false;
    }

    /// Processes a single key event for `Win+Shift+S` / `Win+Shift+A` detection.
    /// `async_win_down` and `async_shift_down` reflect OS modifier state to prevent stuck modifiers.
    pub fn handle_key_event(
        &mut self,
        vk: u16,
        is_down: bool,
        is_up: bool,
        capture_active: bool,
        async_win_down: bool,
        async_shift_down: bool,
    ) -> HookDecision {
        if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
            if is_down {
                self.win_down = true;
            } else if is_up {
                self.win_down = false;
                self.clear_suppressed();
            }
            return HookDecision::PassThrough;
        }

        if vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 || vk == VK_SHIFT.0 {
            if is_down {
                self.shift_down = true;
            } else if is_up {
                self.shift_down = false;
                self.clear_suppressed();
            }
            return HookDecision::PassThrough;
        }

        let trigger = if vk == VK_S.0 && self.intercept_s {
            Some((TriggerKind::NormalCapture, &mut self.s_suppressed))
        } else if vk == VK_A.0 && self.intercept_a {
            Some((TriggerKind::BatchCapture, &mut self.a_suppressed))
        } else {
            None
        };

        if let Some((kind, suppressed_flag)) = trigger {
            if is_down {
                let win_active = self.win_down && async_win_down;
                let shift_active = self.shift_down && async_shift_down;

                if !async_win_down {
                    self.win_down = false;
                }
                if !async_shift_down {
                    self.shift_down = false;
                }

                if win_active && shift_active {
                    if !*suppressed_flag && !capture_active {
                        *suppressed_flag = true;
                        return HookDecision::SuppressAndTrigger(kind);
                    }
                    *suppressed_flag = true;
                    return HookDecision::SuppressOnly;
                } else {
                    *suppressed_flag = false;
                }
            } else if is_up && *suppressed_flag {
                *suppressed_flag = false;
                return HookDecision::SuppressOnly;
            }
        }

        HookDecision::PassThrough
    }
}

// Keep file I/O and the logger mutex off the low-level hook thread.
static TRACE: std::sync::OnceLock<mpsc::SyncSender<&'static str>> = std::sync::OnceLock::new();
fn trace(event: &'static str) {
    if let Some(tx) = TRACE.get() {
        let _ = tx.try_send(event);
    }
}
static HOOK_TRACKER: Mutex<Option<HotkeyTracker>> = Mutex::new(None);
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static MSG_NORMAL: AtomicU32 = AtomicU32::new(0);
static MSG_BATCH: AtomicU32 = AtomicU32::new(0);
static CAPTURE_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_capture_active(active: bool) {
    CAPTURE_ACTIVE.store(active, Ordering::SeqCst);
    if !active {
        if let Ok(mut guard) = HOOK_TRACKER.lock() {
            if let Some(tracker) = guard.as_mut() {
                tracker.clear_suppressed();
            }
        }
    }
}

/// Runs `WH_KEYBOARD_LL` on a dedicated nonblocking message-loop thread so UI/disk
/// operations on the main thread can never trigger Windows hook timeouts.
pub struct KeyboardHook {
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

impl KeyboardHook {
    pub fn install(
        target_hwnd: HWND,
        msg_normal: u32,
        msg_batch: u32,
        intercept_s: bool,
        intercept_a: bool,
    ) -> Result<Self, String> {
        TRACE.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<&'static str>(64);
            let _ = thread::Builder::new()
                .name("EzSnipShortcutLog".into())
                .spawn(move || {
                    for event in rx {
                        log_info("hotkey", event);
                    }
                });
            tx
        });
        TARGET_HWND.store(target_hwnd.0 as isize, Ordering::SeqCst);
        MSG_NORMAL.store(msg_normal, Ordering::SeqCst);
        MSG_BATCH.store(msg_batch, Ordering::SeqCst);
        if let Ok(mut guard) = HOOK_TRACKER.lock() {
            *guard = Some(HotkeyTracker::new(intercept_s, intercept_a));
        }

        let (tx, rx) = mpsc::channel::<Result<u32, String>>();

        let handle = thread::Builder::new()
            .name("EzSnipHotkeyThread".to_string())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let hhook =
                    match SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                    {
                        Ok(h) => h,
                        Err(e) => {
                            let _ = tx.send(Err(format!(
                                "SetWindowsHookExW(WH_KEYBOARD_LL) failed: {e}"
                            )));
                            return;
                        }
                    };

                let _ = tx.send(Ok(tid));
                log_info(
                    "hotkey",
                    &format!(
                        "Keyboard hook installed on dedicated thread {tid} (S={intercept_s}, A={intercept_a})"
                    ),
                );

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = UnhookWindowsHookEx(hhook);
                log_info("hotkey", "Keyboard hook uninstalled cleanly");
            })
            .map_err(|e| format!("Failed to spawn hotkey thread: {e}"))?;

        match rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                join_handle: Some(handle),
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                log_error("hotkey", &e);
                Err(e)
            }
            Err(e) => {
                let _ = handle.join();
                let msg = format!("Hotkey thread startup channel failed: {e}");
                log_error("hotkey", &msg);
                Err(msg)
            }
        }
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
        TARGET_HWND.store(0, Ordering::SeqCst);
        if let Ok(mut guard) = HOOK_TRACKER.lock() {
            *guard = None;
        }
    }
}

fn is_key_physically_down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

unsafe extern "system" fn low_level_keyboard_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code != HC_ACTION as i32 {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    let kb = &*(l_param.0 as *const KBDLLHOOKSTRUCT);
    let msg = w_param.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

    if !is_down && !is_up {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    let vk = kb.vkCode as u16;
    if vk != VK_LWIN.0
        && vk != VK_RWIN.0
        && vk != VK_LSHIFT.0
        && vk != VK_RSHIFT.0
        && vk != VK_SHIFT.0
        && vk != VK_S.0
        && vk != VK_A.0
    {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    let async_win_down = is_key_physically_down(VK_LWIN.0) || is_key_physically_down(VK_RWIN.0);
    let async_shift_down = is_key_physically_down(VK_LSHIFT.0)
        || is_key_physically_down(VK_RSHIFT.0)
        || is_key_physically_down(VK_SHIFT.0);
    let capture_active = CAPTURE_ACTIVE.load(Ordering::SeqCst);

    let decision = if let Ok(mut guard) = HOOK_TRACKER.try_lock() {
        if let Some(tracker) = guard.as_mut() {
            tracker.handle_key_event(
                vk,
                is_down,
                is_up,
                capture_active,
                async_win_down,
                async_shift_down,
            )
        } else {
            HookDecision::PassThrough
        }
    } else {
        HookDecision::PassThrough
    };

    if vk == VK_A.0 && is_down && async_win_down && async_shift_down {
        trace(match decision {
            HookDecision::PassThrough => "append chord passed through",
            HookDecision::SuppressOnly if capture_active => "append rejected: capture active",
            HookDecision::SuppressOnly => "append suppressed: repeat",
            _ => "append chord detected",
        });
    }
    match decision {
        HookDecision::PassThrough => CallNextHookEx(None, n_code, w_param, l_param),
        HookDecision::SuppressOnly => LRESULT(1),
        HookDecision::SuppressAndTrigger(kind) => {
            let hwnd_raw = TARGET_HWND.load(Ordering::SeqCst);
            let msg_id = match kind {
                TriggerKind::NormalCapture => MSG_NORMAL.load(Ordering::SeqCst),
                TriggerKind::BatchCapture => MSG_BATCH.load(Ordering::SeqCst),
            };
            if hwnd_raw != 0 && msg_id != 0 {
                let posted = PostMessageW(
                    HWND(hwnd_raw as *mut std::ffi::c_void),
                    msg_id,
                    WPARAM(0),
                    LPARAM(0),
                );
                if kind == TriggerKind::BatchCapture {
                    trace(if posted.is_ok() {
                        "append posted"
                    } else {
                        "append post failed"
                    });
                }
            } else if kind == TriggerKind::BatchCapture {
                trace("append target unavailable");
            }
            LRESULT(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_shift_a_triggers_batch_while_win_shift_s_passes_through_by_default() {
        let mut t = HotkeyTracker::new(false, true);

        t.handle_key_event(VK_LWIN.0, true, false, false, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, false, true, true);

        assert_eq!(
            t.handle_key_event(VK_S.0, true, false, false, true, true),
            HookDecision::PassThrough
        );

        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, false, true, true),
            HookDecision::SuppressAndTrigger(TriggerKind::BatchCapture)
        );
        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, false, true, true),
            HookDecision::SuppressOnly
        );
        assert_eq!(
            t.handle_key_event(VK_A.0, false, true, false, true, true),
            HookDecision::SuppressOnly
        );
    }

    #[test]
    fn missed_key_up_does_not_stick_trigger_after_modifier_release() {
        let mut t = HotkeyTracker::new(false, true);

        t.handle_key_event(VK_LWIN.0, true, false, false, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, false, true, true);
        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, false, true, true),
            HookDecision::SuppressAndTrigger(TriggerKind::BatchCapture)
        );

        // Simulate missed VK_A key-up before modifiers are released
        t.handle_key_event(VK_LWIN.0, false, true, false, false, true);
        t.handle_key_event(VK_LSHIFT.0, false, true, false, false, false);

        // Next Win+Shift+A must still trigger
        t.handle_key_event(VK_LWIN.0, true, false, false, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, false, true, true);
        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, false, true, true),
            HookDecision::SuppressAndTrigger(TriggerKind::BatchCapture)
        );
    }

    #[test]
    fn optional_win_shift_s_replacement_triggers_normal_capture() {
        let mut t = HotkeyTracker::new(true, true);
        t.handle_key_event(VK_LWIN.0, true, false, false, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, false, true, true);

        assert_eq!(
            t.handle_key_event(VK_S.0, true, false, false, true, true),
            HookDecision::SuppressAndTrigger(TriggerKind::NormalCapture)
        );
    }

    #[test]
    fn prevents_stuck_modifier_when_os_async_state_is_up() {
        let mut t = HotkeyTracker::new(true, true);
        t.handle_key_event(VK_LWIN.0, true, false, false, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, false, true, true);

        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, false, false, true),
            HookDecision::PassThrough
        );
    }

    #[test]
    fn suppresses_without_retriggering_when_capture_active() {
        let mut t = HotkeyTracker::new(true, true);
        t.handle_key_event(VK_LWIN.0, true, false, true, true, false);
        t.handle_key_event(VK_LSHIFT.0, true, false, true, true, true);

        assert_eq!(
            t.handle_key_event(VK_A.0, true, false, true, true, true),
            HookDecision::SuppressOnly
        );
        assert_eq!(
            t.handle_key_event(VK_A.0, false, true, true, true, true),
            HookDecision::SuppressOnly
        );
    }
}
