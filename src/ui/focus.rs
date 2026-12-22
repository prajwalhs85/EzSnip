//! Foreground ownership and thread-local focus are independent on Windows.
use windows::Win32::{
    Foundation::HWND,
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetActiveWindow, SetFocus},
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
            IsWindowVisible, SetForegroundWindow,
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    window: HWND,
    thread: u32,
}
impl Target {
    pub(super) fn current() -> Self {
        unsafe { Self::new(GetForegroundWindow()) }
    }
    fn new(window: HWND) -> Self {
        let thread = unsafe { GetWindowThreadProcessId(window, None) };
        Self { window, thread }
    }
    fn valid(self) -> bool {
        unsafe {
            self.thread != 0
                && self == Self::new(self.window)
                && IsWindowVisible(self.window).as_bool()
                && !IsIconic(self.window).as_bool()
        }
    }
}

#[derive(Debug)]
struct Ownership {
    foreground: HWND,
    active: HWND,
    focus: HWND,
}
impl Ownership {
    fn read() -> Self {
        unsafe {
            Self {
                foreground: GetForegroundWindow(),
                active: GetActiveWindow(),
                focus: GetFocus(),
            }
        }
    }
    fn ready(&self, overlay: HWND) -> bool {
        self.foreground == overlay && self.active == overlay && self.focus == overlay
    }
}

// Never retry against an unrelated application the user switched to during opening.
fn acquire(overlay: HWND, previous: HWND, mut attempt: impl FnMut(bool) -> Ownership) -> bool {
    let first = attempt(false);
    if first.ready(overlay) {
        return true;
    }
    if first.foreground != previous && first.foreground != overlay {
        return false;
    }
    attempt(true).ready(overlay)
}

struct Joined(u32, u32);
impl Drop for Joined {
    fn drop(&mut self) {
        unsafe {
            let _ = AttachThreadInput(self.0, self.1, false);
        }
    }
}

pub(super) fn activate(overlay: HWND, previous: Target) -> bool {
    acquire(overlay, previous.window, |retry| unsafe {
        let current = Target::current();
        if current.window != overlay && current != previous && current.thread != 0 {
            return Ownership::read();
        }
        let tid = GetCurrentThreadId();
        // Briefly share input only after a denied foreground request. Never hold
        // the link across the overlay pump, logging, or a scrolling session.
        let mut hung = false;
        let mut attempted = false;
        let mut attach_error = None;
        let joined = if retry
            && current == previous
            && current.thread != 0
            && tid != current.thread
            && {
                hung = IsHungAppWindow(current.window).as_bool();
                !hung
            }
            && {
                attempted = true;
                let attached = AttachThreadInput(tid, current.thread, true).as_bool();
                if !attached {
                    attach_error = Some(windows::Win32::Foundation::GetLastError().0);
                }
                attached
            } {
            Some(Joined(tid, current.thread))
        } else {
            None
        };
        let linked = joined.is_some();
        let requested = SetForegroundWindow(overlay).as_bool();
        if GetForegroundWindow() == overlay || linked {
            let _ = SetActiveWindow(overlay);
            let _ = SetFocus(overlay);
        }
        drop(joined);
        let state = Ownership::read();
        crate::logger::scroll_trace(|| {
            format!("activation retry={retry} previous_unchanged={} foreground_thread_missing={} same_thread={} hung={hung} attach_attempted={attempted} error={attach_error:?} foreground_request={requested}",current==previous,current.thread==0,tid==current.thread)
        });
        crate::logger::log_info(
            "overlay",
            &format!(
                "activation retry={retry} joined={linked} foreground={} active={} focus={}",
                state.foreground == overlay,
                state.active == overlay,
                state.focus == overlay
            ),
        );
        state
    })
}

fn destination(
    overlay: HWND,
    foreground: HWND,
    previous: Target,
    selected: Option<Target>,
) -> Option<Target> {
    (foreground == overlay).then_some(selected.unwrap_or(previous))
}

pub(super) fn restore(overlay: HWND, previous: Target, scroll: Option<crate::capture::Rect>) {
    let selected = scroll
        .and_then(crate::capture::scroll_target)
        .map(Target::new)
        .filter(|t| t.valid());
    unsafe {
        if let Some(to) =
            destination(overlay, GetForegroundWindow(), previous, selected).filter(|t| t.valid())
        {
            let accepted = SetForegroundWindow(to.window).as_bool();
            crate::logger::log_info(
                "overlay",
                &format!(
                    "restore scroll={} accepted={accepted} foreground={}",
                    scroll.is_some(),
                    GetForegroundWindow() == to.window
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn h(n: usize) -> HWND {
        HWND(n as *mut _)
    }
    #[test]
    fn repeated_activation_replays_s22_foreground_denial() {
        for cycle in 0..12 {
            let overlay = h(100 + cycle);
            let previous = h(1 + cycle);
            let mut calls = vec![];
            let success = acquire(overlay, previous, |retry| {
                calls.push(retry);
                // S2.2 reported foreground=false focus=true on the second open.
                Ownership {
                    foreground: if cycle % 2 == 1 && !retry {
                        previous
                    } else {
                        overlay
                    },
                    active: overlay,
                    focus: overlay,
                }
            });
            assert!(success);
            assert_eq!(calls.len(), 1 + cycle % 2);
        }
    }
    #[test]
    fn persistent_denial_or_missing_focus_is_not_ready() {
        for (foreground, active, focus) in
            [(h(2), h(1), h(1)), (h(1), h(1), h(2)), (h(1), h(2), h(1))]
        {
            assert!(!acquire(h(1), h(2), |_| Ownership {
                foreground,
                active,
                focus
            }));
        }
        assert!(!acquire(h(1), h(2), |retry| {
            assert!(!retry);
            Ownership {
                foreground: h(3),
                active: h(1),
                focus: h(1),
            }
        }));
    }
    #[test]
    fn cancel_restores_previous_scroll_selects_target_and_switch_is_respected() {
        let previous = Target {
            window: h(2),
            thread: 2,
        };
        let selected = Target {
            window: h(3),
            thread: 3,
        };
        assert_eq!(destination(h(1), h(1), previous, None), Some(previous));
        assert_eq!(
            destination(h(1), h(1), previous, Some(selected)),
            Some(selected)
        );
        assert_eq!(destination(h(1), h(4), previous, Some(selected)), None);
    }
}
