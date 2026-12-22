//! Short-lived filters on the UI thread. Never redirect input or synthesize
//! system-wide keystrokes. Native scroll commands go directly to a verified HWND.
use super::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_UP,
};

struct Scope {
    target: HWND,
    rect: Rect,
    owner: HWND,
    signals: Arc<Signals>,
}
thread_local! {static SCOPE:RefCell<Option<Scope>>=const{RefCell::new(None)};}
pub(super) struct Guard {
    keyboard: HHOOK,
    mouse: HHOOK,
}

impl Guard {
    pub(super) fn install(
        owner: HWND,
        target: HWND,
        rect: Rect,
        signals: Arc<Signals>,
    ) -> Result<Self, String> {
        unsafe {
            if target.is_invalid() || GetForegroundWindow() != target {
                return Err("Focus the scrolling window and retry.".into());
            }
            let keyboard =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), None, 0).map_err(|e| e.to_string())?;
            let mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnhookWindowsHookEx(keyboard);
                    return Err(e.to_string());
                }
            };
            signals.driving.store(true, Ordering::Release);
            SCOPE.with(|s| {
                s.replace(Some(Scope {
                    owner,
                    target,
                    rect,
                    signals,
                }))
            });
            Ok(Self { keyboard, mouse })
        }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        SCOPE.with(|s| {
            if let Some(scope) = s.take() {
                scope.signals.driving.store(false, Ordering::Release);
            }
        });
        unsafe {
            let _ = UnhookWindowsHookEx(self.mouse);
            let _ = UnhookWindowsHookEx(self.keyboard);
        }
    }
}

fn active(s: &Signals, foreground: bool) -> bool {
    if !s.driving.load(Ordering::Acquire) {
        return false;
    }
    if !foreground {
        s.cancel.store(true, Ordering::Release);
    }
    foreground && !s.cancel.load(Ordering::Acquire)
}
fn navigation(key: u16, modified: bool) -> bool {
    !modified
        && [
            VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_SPACE,
        ]
        .iter()
        .any(|k| k.0 == key)
}
pub(super) unsafe fn modified() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .iter()
        .any(|k| GetAsyncKeyState(k.0.into()) < 0)
}
unsafe extern "system" fn key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && w.0 == WM_KEYDOWN as usize {
        let vk = (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode as u16;
        if SCOPE.with(|cell| {
            let scope = cell.borrow();
            let Some(s) = scope.as_ref() else {
                return false;
            };
            if !active(&s.signals, GetForegroundWindow() == s.target) || modified() {
                return false;
            }
            if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
                let id = if vk == VK_ESCAPE.0 { CANCEL } else { FINISH };
                if id == CANCEL {
                    s.signals.cancel.store(true, Ordering::Release);
                } else {
                    s.signals.finish.store(true, Ordering::Release);
                }
                let _ = PostMessageW(s.owner, WM_SCROLL_TOOLBAR_ACTION, WPARAM(id), LPARAM(0));
                return true;
            }
            navigation(vk, false)
        }) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w, l)
}
unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(w.0 as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        let pt = (*(l.0 as *const MSLLHOOKSTRUCT)).pt;
        if SCOPE.with(|cell| {
            cell.borrow().as_ref().is_some_and(|s| {
                active(&s.signals, GetForegroundWindow() == s.target)
                    && s.rect.contains(pt.x, pt.y)
                    && !modified()
                    && GetAncestor(WindowFromPoint(pt), GA_ROOT) == s.target
            })
        }) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w, l)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_passes_input_through_on_every_exit() {
        for cancelled in [false, true] {
            let s = Signals::default();
            s.driving.store(true, Ordering::Release);
            assert!(active(&s, true));
            if cancelled {
                s.cancel.store(true, Ordering::Release)
            } else {
                s.driving.store(false, Ordering::Release)
            }
            assert!(!active(&s, true));
            assert!(!active(&s, false));
            assert_eq!(
                s.cancel.load(Ordering::Acquire),
                cancelled || s.driving.load(Ordering::Acquire)
            );
        }
    }
    #[test]
    fn only_plain_navigation_and_active_target_are_filtered() {
        assert!(navigation(VK_DOWN.0, false));
        for key in [VK_ESCAPE, VK_RETURN, VK_LWIN, VK_MENU] {
            assert!(!navigation(key.0, false));
        }
        assert!(!navigation(VK_HOME.0, true));
        let s = Signals::default();
        assert!(!active(&s, true));
        s.driving.store(true, Ordering::Release);
        assert!(active(&s, true));
        assert!(!active(&s, false));
        assert!(!active(&s, true));
        assert!(s.check().is_err());
    }
}
