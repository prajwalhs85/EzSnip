#![windows_subsystem = "windows"]

mod batch;
mod capture;
mod clipboard;
mod collection;
mod compose;
mod hotkey;
mod logger;
mod scroll;
mod settings;
mod ui;

use std::cell::RefCell;
use std::rc::Rc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongPtrW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, MB_ICONERROR, MB_OK, MSG,
    WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_CREATE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::batch::BatchStore;
use crate::capture::{capture_virtual_screen, CapturedImage};
use crate::clipboard::copy_image_to_clipboard;
use crate::collection::SessionCollection;
use crate::compose::{compose_from_paths, BatchLayout, ComposeConfig, CompositionResult};
use crate::hotkey::KeyboardHook;
use crate::logger::{log_error, log_info};
use crate::settings::{AppSettings, CompositionPrefs};
use crate::ui::collection_window::{
    CollectionTab, CollectionWindowManager, BATCH_UI_LAYOUT_GRID, BATCH_UI_LAYOUT_HORIZ,
    BATCH_UI_LAYOUT_VERT, BATCH_UI_NEW, BATCH_UI_OPEN_BATCH_LIMIT, BATCH_UI_OPEN_SETTINGS,
    BATCH_UI_UNDO, WM_BATCH_UI_ACTION, WM_COLLECTION_CHANGED,
};
use crate::ui::notification::{
    NotificationContent, NotificationManager, NOTIFY_ACTION_COLLECTION, NOTIFY_ACTION_NEW_BATCH,
    NOTIFY_ACTION_PREVIEW, NOTIFY_ACTION_SAVE, NOTIFY_ACTION_UNDO_BATCH, WM_NOTIFICATION_ACTION,
};
use crate::ui::overlay::{run_capture_overlay, CaptureMode};
use crate::ui::settings_window::{SettingsWindowManager, SECTION_LIMITS, WM_SETTINGS_APPLIED};
use crate::ui::theme::{Theme, UiConfig};
use crate::ui::tray::{
    save_png_dialog, show_tray_menu, to_wide_null, TrayIcon, IDM_ABOUT, IDM_CAPTURE_BATCH,
    IDM_CAPTURE_FULLSCREEN, IDM_CAPTURE_REGION, IDM_CAPTURE_WINDOW, IDM_EXIT, IDM_NEW_BATCH,
    IDM_NEW_SESSION, IDM_OPEN_COLLECTION, IDM_SAVE_LAST_PNG, IDM_SETTINGS, IDM_TOGGLE_HOTKEY,
    IDM_TOGGLE_HOTKEY_A, WM_HOTKEY_TRIGGER, WM_TRAYICON,
};

const TRAY_WINDOW_CLASS: &str = "EzSnipTrayWindowClass";
const WM_HOTKEY_BATCH: u32 = WM_APP + 3;
const WM_ACTIVATE_COLLECTION: u32 = WM_APP + 12;
const WM_COMPOSE_DONE: u32 = WM_APP + 14;

use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
struct ComposeJobOutput {
    clipboard_seq: u32,
    job_id: usize,
    batch_gen: u64,
    show_notification: bool,
    copy_clipboard: bool,
    result: Result<CompositionResult, String>,
}

fn batch_at_capacity(current_len: usize, limit: usize, new_batch: bool) -> bool {
    !new_batch && current_len >= limit
}

fn should_accept_compose_result(
    current_job: usize,
    current_gen: u64,
    result_job: usize,
    result_gen: u64,
) -> bool {
    result_job == current_job && result_gen == current_gen
}

struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    fn acquire() -> Option<Self> {
        let name = to_wide_null("Local\\EzSnip_SingleInstance_Mutex");
        unsafe {
            let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr())).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn format_local_time() -> String {
    let lt = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", lt.wHour, lt.wMinute, lt.wSecond)
}

fn store_batch_capture(
    batch: &mut BatchStore,
    captured: &ui::overlay::CaptureResult,
) -> Result<batch::BatchItem, String> {
    if captured.new_batch {
        batch.new_batch_capture(&captured.image, format_local_time())
    } else {
        batch.append_capture(&captured.image, format_local_time())
    }
}

struct AppState {
    hwnd: HWND,
    tray: Option<TrayIcon>,
    hook: Option<KeyboardHook>,
    hotkey_available: bool,
    last_capture: Option<CapturedImage>,
    capturing: bool,
    scroll: Option<scroll::Session>,
    theme: Theme,
    settings: AppSettings,
    collection: Rc<RefCell<SessionCollection>>,
    batch: Rc<RefCell<BatchStore>>,
    latest_composition: Rc<RefCell<Option<CompositionResult>>>,
    compose_job_seq: usize,
    notifications: NotificationManager,
    collection_window: CollectionWindowManager,
    settings_window: SettingsWindowManager,
}

impl AppState {
    fn new(hwnd: HWND) -> Result<Self, String> {
        let tray = TrayIcon::new(hwnd, "EzSnip").inspect_err(|e| {
            log_error("tray", e);
        })?;

        let settings_path = AppSettings::default_path();
        let settings = AppSettings::load(&settings_path);
        if let Err(e) = settings::sync_windows_startup(settings.launch_at_startup) {
            log_error("startup", &format!("Failed to sync Windows startup: {e}"));
        }

        let (hook, hotkey_available) =
            if settings.intercept_win_shift_s || settings.intercept_win_shift_a {
                match KeyboardHook::install(
                    hwnd,
                    WM_HOTKEY_TRIGGER,
                    WM_HOTKEY_BATCH,
                    settings.intercept_win_shift_s,
                    settings.intercept_win_shift_a,
                ) {
                    Ok(h) => (Some(h), true),
                    Err(e) => {
                        log_error("hotkey", &e);
                        (None, false)
                    }
                }
            } else {
                (None, true)
            };

        let collection = SessionCollection::open_or_create(
            SessionCollection::default_base_dir(),
            UiConfig::THUMBNAIL_CACHE_CAPACITY,
            UiConfig::THUMBNAIL_MAX_W,
            UiConfig::THUMBNAIL_MAX_H,
            settings.max_session_items,
        )
        .inspect_err(|e| {
            log_error("session", e);
        })?;

        let batch =
            BatchStore::open_or_create(BatchStore::default_base_dir()).inspect_err(|e| {
                log_error("batch", e);
            })?;

        let mut state = Self {
            hwnd,
            tray: Some(tray),
            hook,
            hotkey_available,
            last_capture: None,
            capturing: false,
            scroll: None,
            theme: Theme::from_settings(&settings),
            settings,
            collection: Rc::new(RefCell::new(collection)),
            batch: Rc::new(RefCell::new(batch)),
            latest_composition: Rc::new(RefCell::new(None)),
            compose_job_seq: 0,
            notifications: NotificationManager::new(),
            collection_window: CollectionWindowManager::new(),
            settings_window: SettingsWindowManager::new(),
        };
        state.refresh_tooltip();
        if !state.batch.borrow().is_empty() {
            state.start_async_compose(false, false);
        }
        Ok(state)
    }

    fn refresh_tooltip(&self) {
        if let Some(tray) = &self.tray {
            let hist_count = self.collection.borrow().len();
            let batch_count = self.batch.borrow().len();
            let shortcut = if !self.hotkey_available {
                "Tray Fallback"
            } else if self.settings.intercept_win_shift_a && self.settings.intercept_win_shift_s {
                "Win+Shift+A/S"
            } else if self.settings.intercept_win_shift_a {
                "Win+Shift+A Batch"
            } else if self.settings.intercept_win_shift_s {
                "Win+Shift+S"
            } else {
                "Shortcuts Off"
            };
            let tip = format!("EzSnip ({shortcut}) • {hist_count} hist / {batch_count} batch");
            tray.update_tooltip(&tip);
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&AppSettings::default_path()) {
            log_error("settings", &e);
        }
    }

    fn reinstall_hook(&mut self) {
        self.hook = None;
        if self.settings.intercept_win_shift_s || self.settings.intercept_win_shift_a {
            match KeyboardHook::install(
                self.hwnd,
                WM_HOTKEY_TRIGGER,
                WM_HOTKEY_BATCH,
                self.settings.intercept_win_shift_s,
                self.settings.intercept_win_shift_a,
            ) {
                Ok(h) => {
                    self.hook = Some(h);
                    self.hotkey_available = true;
                }
                Err(e) => {
                    self.hotkey_available = false;
                    log_error("hotkey", &e);
                    show_error(self.hwnd, "Hotkey Error", &e);
                }
            }
        }
        self.refresh_tooltip();
    }

    fn toggle_hotkey_s(&mut self) {
        self.settings.intercept_win_shift_s = !self.settings.intercept_win_shift_s;
        self.save_settings();
        self.reinstall_hook();
    }

    fn toggle_hotkey_a(&mut self) {
        self.settings.intercept_win_shift_a = !self.settings.intercept_win_shift_a;
        self.save_settings();
        self.reinstall_hook();
    }

    fn show_notification(&mut self, content: NotificationContent) {
        let dur = self.settings.notification_duration_ms;
        self.notifications.show(self.hwnd, self.theme, content, dur);
    }

    fn update_capture_mode(&mut self, mode: CaptureMode) {
        if mode != CaptureMode::Fullscreen && self.settings.last_capture_mode != mode {
            self.settings.last_capture_mode = mode;
            self.save_settings();
        }
    }

    fn start_normal_capture(&mut self, mode: CaptureMode) {
        if self.capturing {
            log_info("capture", "Rejected normal capture: capture already active");
            return;
        }
        self.capturing = true;
        self.update_capture_mode(mode);
        hotkey::set_capture_active(true);
        self.notifications.hide();

        let capture_res =
            (|| -> Result<(Option<crate::ui::overlay::CaptureResult>, CaptureMode), String> {
                let snapshot = capture_virtual_screen()?;
                run_capture_overlay(snapshot, mode, None, self.theme)
            })();

        hotkey::set_capture_active(false);
        self.capturing = false;

        match capture_res {
            Err(e) => {
                log_error("capture", &e);
                self.show_notification(NotificationContent::Error {
                    title: "Capture Failed".to_string(),
                    message: e,
                });
            }
            Ok((None, final_mode)) => {
                self.update_capture_mode(final_mode);
            }
            Ok((Some(captured), final_mode)) => {
                self.update_capture_mode(final_mode);

                let (clipboard_ok, clipboard_status) =
                    match copy_image_to_clipboard(&captured.image) {
                        Ok(()) => (true, "Copied to clipboard".to_string()),
                        Err(e) => {
                            log_error("clipboard", &e);
                            (false, format!("Clipboard failed: {e}"))
                        }
                    };

                let thumb = captured
                    .image
                    .scaled_to_fit(UiConfig::THUMBNAIL_MAX_W, UiConfig::THUMBNAIL_MAX_H);
                let add_res = self
                    .collection
                    .borrow_mut()
                    .add_capture(&captured.image, format_local_time());

                match add_res {
                    Ok(outcome) => {
                        self.last_capture = Some(captured.image.clone());
                        self.refresh_tooltip();
                        self.collection_window.refresh_if_open(
                            self.theme,
                            self.settings.batch_layout,
                            self.settings.max_batch_items,
                        );

                        self.show_notification(NotificationContent::Success {
                            item_id: outcome.item.id,
                            png_bytes: std::fs::metadata(&outcome.item.file_path)
                                .ok()
                                .map(|m| m.len()),
                            thumbnail: thumb,
                            width: outcome.item.width,
                            height: outcome.item.height,
                            clipboard_ok,
                            clipboard_status,
                            session_count: outcome.session_count,
                            duplicate_of: outcome.item.duplicate_of,
                        });

                        if captured.save_png {
                            if let Some(path) = save_png_dialog(self.hwnd) {
                                if let Err(e) = captured.image.save_png(&path) {
                                    log_error("session", &e);
                                    self.show_notification(NotificationContent::Error {
                                        title: "Save PNG Failed".to_string(),
                                        message: e,
                                    });
                                }
                            }
                        }
                    }
                    Err(e) => {
                        log_error("session", &e);
                        self.last_capture = Some(captured.image);
                        self.show_notification(NotificationContent::Error {
                            title: "Session Storage Failed".to_string(),
                            message: format!("{e} ({clipboard_status})"),
                        });
                    }
                }
            }
        }
    }

    fn start_batch_capture(&mut self, mode: CaptureMode) {
        log_info("capture", "append handler entered");
        if self.capturing {
            log_info("capture", "Rejected batch capture: capture already active");
            return;
        }
        self.capturing = true;
        self.update_capture_mode(mode);
        hotkey::set_capture_active(true);
        self.notifications.hide();

        let capture_res =
            (|| -> Result<(Option<crate::ui::overlay::CaptureResult>, CaptureMode), String> {
                let snapshot = capture_virtual_screen()?;
                let count = self.batch.borrow().len();
                run_capture_overlay(
                    snapshot,
                    mode,
                    Some((count, self.settings.max_batch_items)),
                    self.theme,
                )
            })();

        hotkey::set_capture_active(false);
        self.capturing = false;

        self.finish_batch_overlay(capture_res);
    }

    fn finish_batch_overlay(
        &mut self,
        capture_res: Result<(Option<ui::overlay::CaptureResult>, CaptureMode), String>,
    ) {
        match capture_res {
            Err(e) => {
                log_error("capture", &e);
                self.show_notification(NotificationContent::Error {
                    title: "Batch Capture Failed".to_string(),
                    message: e,
                });
            }
            Ok((None, final_mode)) => {
                // Cancelled: do not corrupt batch or overwrite clipboard.
                log_info("capture", "Batch capture cancelled by user");
                self.update_capture_mode(final_mode);
            }
            Ok((Some(captured), final_mode)) => {
                self.update_capture_mode(final_mode);
                let new_batch = captured.new_batch;
                let cur_len = self.batch.borrow().len();
                let limit = self.settings.max_batch_items;
                if batch_at_capacity(cur_len, limit, new_batch) {
                    log_info(
                        "batch",
                        &format!("Batch capacity reached ({cur_len}/{limit}); append rejected"),
                    );
                    self.show_notification(NotificationContent::Error {
                        title: format!("Batch Full ({cur_len}/{limit})"),
                        message: "Press N or New Batch to archive and start a new batch."
                            .to_string(),
                    });
                    return;
                }
                if let Some(rect) = captured.scroll {
                    self.start_scroll(rect, captured.image, new_batch, self.theme);
                    return;
                }
                log_info(
                    "capture",
                    &format!("Overlay returned new_batch={new_batch}"),
                );
                let add_res = store_batch_capture(&mut self.batch.borrow_mut(), &captured);

                match add_res {
                    Ok(item) => {
                        let b = self.batch.borrow();
                        log_info(
                            "batch",
                            &format!(
                                "{} capture #{} (count={}, gen={})",
                                if new_batch {
                                    "New Batch retained"
                                } else {
                                    "Appended"
                                },
                                item.id,
                                b.len(),
                                b.generation()
                            ),
                        );
                        drop(b);
                        if new_batch {
                            compose::worker::invalidate_batch();
                            self.compose_job_seq += 1;
                            *self.latest_composition.borrow_mut() = None;
                        }
                        self.refresh_tooltip();
                        self.start_async_compose(true, true);
                    }
                    Err(e) => {
                        log_error("batch", &e);
                        self.show_notification(NotificationContent::Error {
                            title: if new_batch {
                                "New Batch Capture Failed".to_string()
                            } else {
                                "Batch Append Failed".to_string()
                            },
                            message: e,
                        });
                    }
                }
            }
        }
    }

    fn start_async_compose(&mut self, show_notification: bool, copy_clipboard: bool) {
        let paths = self.batch.borrow().item_paths();
        if paths.is_empty() {
            *self.latest_composition.borrow_mut() = None;
            self.collection_window.refresh_if_open(
                self.theme,
                self.settings.batch_layout,
                self.settings.max_batch_items,
            );
            return;
        }

        compose::worker::invalidate_batch();
        self.compose_job_seq += 1;
        let job_id = self.compose_job_seq;
        let batch_gen = self.batch.borrow().generation();
        let layout = self.settings.batch_layout;
        let hwnd_raw = self.hwnd.0 as isize;

        *self.latest_composition.borrow_mut() = None;
        self.collection_window.refresh_if_open(
            self.theme,
            self.settings.batch_layout,
            self.settings.max_batch_items,
        );
        let clipboard_seq = unsafe { GetClipboardSequenceNumber() };
        let epoch = compose::worker::epoch();
        compose::worker::submit(false, move || {
            let result = compose_from_paths(
                &paths,
                layout,
                &ComposeConfig::default(),
                Some(compose::worker::Ticket::Batch(epoch)),
            );
            if epoch != compose::worker::epoch() {
                return;
            }
            let payload = Box::new(ComposeJobOutput {
                clipboard_seq,
                job_id,
                batch_gen,
                show_notification,
                copy_clipboard,
                result,
            });
            let ptr = Box::into_raw(payload) as isize;
            unsafe {
                if PostMessageW(
                    HWND(hwnd_raw as *mut std::ffi::c_void),
                    WM_COMPOSE_DONE,
                    WPARAM(job_id),
                    LPARAM(ptr),
                )
                .is_err()
                {
                    drop(Box::from_raw(ptr as *mut ComposeJobOutput));
                }
            }
        });
    }

    fn handle_compose_done(&mut self, output: ComposeJobOutput) {
        self.publish_composition(output, false);
    }
    fn publish_composition(&mut self, output: ComposeJobOutput, copied: bool) {
        let current_gen = self.batch.borrow().generation();
        if !should_accept_compose_result(
            self.compose_job_seq,
            current_gen,
            output.job_id,
            output.batch_gen,
        ) {
            log_info(
                "compose",
                &format!(
                    "Discarded stale composition job={} (current={}) gen={} (current={})",
                    output.job_id, self.compose_job_seq, output.batch_gen, current_gen
                ),
            );
            return;
        }

        match output.result {
            Err(e) => {
                log_error("compose", &e);
                if output.show_notification {
                    self.show_notification(NotificationContent::Error {
                        title: "Batch Compose Failed".to_string(),
                        message: e,
                    });
                }
            }
            Ok(comp) => {
                let Some(first_page) = comp.pages.first() else {
                    return;
                };
                let (clipboard_ok, clipboard_status) = if copied {
                    (
                        true,
                        if comp.pages.len() > 1 {
                            format!("Only page 1 of {} copied", comp.pages.len())
                        } else {
                            "Copied to clipboard".into()
                        },
                    )
                } else if output.copy_clipboard
                    && unsafe { GetClipboardSequenceNumber() } != output.clipboard_seq
                {
                    (false, "Clipboard changed • copy in Batch".into())
                } else if output.copy_clipboard {
                    match clipboard::copy_checked(first_page, self.hwnd, Some(output.clipboard_seq))
                    {
                        Ok(()) => (
                            true,
                            if comp.pages.len() > 1 {
                                format!("Only page 1 of {} copied", comp.pages.len())
                            } else {
                                "Copied to clipboard".into()
                            },
                        ),
                        Err(e) => {
                            log_error("clipboard", &e);
                            (false, format!("Clipboard failed: {e}"))
                        }
                    }
                } else {
                    (true, "Batch restored".to_string())
                };

                let thumb =
                    first_page.scaled_to_fit(UiConfig::THUMBNAIL_MAX_W, UiConfig::THUMBNAIL_MAX_H);
                let width = first_page.width;
                let height = first_page.height;
                let png_bytes = comp.png[0].len();
                let page_count = comp.pages.len();
                let batch_count = self.batch.borrow().len();

                *self.latest_composition.borrow_mut() = Some(comp);
                self.collection_window.refresh_if_open(
                    self.theme,
                    self.settings.batch_layout,
                    self.settings.max_batch_items,
                );

                if output.show_notification {
                    self.show_notification(NotificationContent::BatchSuccess {
                        generation: current_gen,
                        png_bytes,
                        thumbnail: thumb,
                        width,
                        height,
                        clipboard_ok,
                        clipboard_status,
                        batch_count,
                        batch_limit: self.settings.max_batch_items,
                        page_count,
                    });
                }
            }
        }
    }

    fn undo_last_batch(&mut self) {
        self.notifications.hide();
        let Some(removed) = self.batch.borrow_mut().undo_last() else {
            return;
        };
        let b = self.batch.borrow();
        log_info(
            "batch",
            &format!(
                "Undid capture #{} (remaining={}, gen={})",
                removed.id,
                b.len(),
                b.generation()
            ),
        );
        drop(b);
        self.refresh_tooltip();
        if self.batch.borrow().is_empty() {
            compose::worker::invalidate_batch();
            self.compose_job_seq += 1;
            *self.latest_composition.borrow_mut() = None;
            self.collection_window.refresh_if_open(
                self.theme,
                self.settings.batch_layout,
                self.settings.max_batch_items,
            );
        } else {
            self.start_async_compose(true, true);
        }
    }

    fn new_batch(&mut self, retain: bool) {
        self.notifications.hide();
        log_info("batch", "New Batch entered; starting archive");
        // Drop RefMut before reading generation or calling any window APIs.
        let result = if retain {
            self.batch.borrow_mut().archive(true)
        } else {
            self.batch.borrow_mut().new_batch()
        };
        log_info("batch", "archive returned");
        match result {
            Ok(archived) => {
                log_info("batch", "invalidating compose job");
                compose::worker::invalidate_batch();
                self.compose_job_seq += 1;
                log_info("batch", "job invalidated; reading generation");
                let gen = self.batch.borrow().generation();
                log_info(
                    "batch",
                    &format!(
                        "New Batch started (gen={}, archived={})",
                        gen,
                        archived
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "none".to_string())
                    ),
                );
                log_info("batch", "clearing composition");
                *self.latest_composition.borrow_mut() = None;
                log_info("batch", "composition cleared; refreshing tooltip");
                self.refresh_tooltip();
                log_info("batch", "tooltip refreshed; refreshing collection");
                self.collection_window.refresh_if_open(
                    self.theme,
                    self.settings.batch_layout,
                    self.settings.max_batch_items,
                );
                log_info("batch", "collection refreshed; New Batch complete");
                if retain {
                    self.start_async_compose(true, true);
                }
            }
            Err(e) => {
                log_error("batch", &e);
                #[cfg(not(test))]
                show_error(self.hwnd, "Batch Archive Error", &e);
            }
        }
    }

    fn set_batch_layout(&mut self, layout: BatchLayout) {
        if self.settings.batch_layout != layout {
            self.settings.batch_layout = layout;
            self.save_settings();
        }
        if !self.batch.borrow().is_empty() {
            self.start_async_compose(false, false);
        }
    }

    fn save_last_png(&self) {
        let Some(img) = &self.last_capture else {
            return;
        };
        if let Some(path) = save_png_dialog(self.hwnd) {
            if let Err(e) = img.save_png(&path) {
                log_error("session", &e);
                show_error(self.hwnd, "Save PNG Error", &e);
            }
        }
    }

    fn save_item_png(&mut self, item_id: u64) {
        let img = match self.collection.borrow().load_full_image(item_id) {
            Ok(i) => i,
            Err(e) => {
                log_error("session", &e);
                show_error(self.hwnd, "Save PNG Error", &e);
                return;
            }
        };
        if let Some(path) = save_png_dialog(self.hwnd) {
            if let Err(e) = img.save_png(&path) {
                log_error("session", &e);
                show_error(self.hwnd, "Save PNG Error", &e);
            }
        }
    }

    fn open_collection(&mut self, tab: CollectionTab, select_id: Option<u64>) {
        self.collection_window.open_or_focus(
            self.hwnd,
            Rc::clone(&self.collection),
            Rc::clone(&self.batch),
            Rc::clone(&self.latest_composition),
            self.settings.batch_layout,
            self.settings.max_batch_items,
            tab,
            self.theme,
            select_id,
        );
    }

    fn new_session(&mut self) {
        if let Err(e) = self.collection.borrow_mut().new_session() {
            log_error("session", &e);
            show_error(self.hwnd, "Session Error", &e);
            return;
        }
        self.last_capture = None;
        self.refresh_tooltip();
        self.collection_window.refresh_if_open(
            self.theme,
            self.settings.batch_layout,
            self.settings.max_batch_items,
        );
    }

    fn open_settings(&mut self) {
        self.open_settings_section(0);
    }

    fn open_settings_section(&mut self, section: usize) {
        let comp_prefs = CompositionPrefs::load(&CompositionPrefs::default_path());
        self.settings_window.open_or_focus_section(
            self.hwnd,
            self.theme,
            self.settings.clone(),
            comp_prefs,
            section,
        );
    }

    fn apply_settings(&mut self) {
        self.notifications.hide();
        self.settings = AppSettings::load(&AppSettings::default_path());
        self.theme = Theme::from_settings(&self.settings);
        let pruned = self
            .collection
            .borrow_mut()
            .set_max_items(self.settings.max_session_items);
        if pruned > 0 {
            log_info(
                "session",
                &format!("History retention pruned {pruned} oldest history items"),
            );
        }
        self.reinstall_hook();
        self.refresh_tooltip();
        self.collection_window.refresh_if_open(
            self.theme,
            self.settings.batch_layout,
            self.settings.max_batch_items,
        );
    }

    fn cleanup(&mut self) {
        self.scroll.take();
        self.hook = None;
        self.notifications.hide();
        self.collection_window.close();
        self.settings_window.close();
        if let Some(mut tray) = self.tray.take() {
            tray.remove();
        }
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn show_error(hwnd: HWND, title: &str, message: &str) {
    let t = to_wide_null(title);
    let m = to_wide_null(message);
    unsafe {
        let _ = MessageBoxW(
            hwnd,
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn show_about(hwnd: HWND) {
    let t = to_wide_null("About EzSnip");
    let msg = format!(
        "EzSnip v{}\nBuild: {}\nTarget: Windows 11 x64\n\nGlobal Shortcuts:\n• Win+Shift+A: Batch Capture & Compose\n• Win+Shift+S: Optional Individual Capture\n\nOverlay Shortcuts:\n• R / W / F / Tab: Rectangle / Window / Fullscreen\n• N: Toggle Append / New Batch\n• S: Save PNG   • Esc: Cancel\n\nIcons: Tabler Icons (MIT License)",
        env!("EZSNIP_VERSION"),
        env!("EZSNIP_BUILD_ID")
    );
    let m = to_wide_null(&msg);
    unsafe {
        let _ = MessageBoxW(
            hwnd,
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
        );
    }
}

fn should_activate_existing_instance<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    !args.into_iter().any(|a| a.as_ref() == "--minimized")
}

fn activate_existing_instance() {
    if !should_activate_existing_instance(std::env::args()) {
        return;
    }
    let class_name = to_wide_null(TRAY_WINDOW_CLASS);
    unsafe {
        if let Ok(existing) = FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()) {
            if !existing.0.is_null() {
                let _ = PostMessageW(existing, WM_ACTIVATE_COLLECTION, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    logger::init();

    let Some(_instance_guard) = SingleInstanceGuard::acquire() else {
        activate_existing_instance();
        return;
    };

    let class_name = to_wide_null(TRAY_WINDOW_CLASS);
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let title = to_wide_null("EzSnip");
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        ) else {
            log_error("tray", "CreateWindowExW for tray owner window failed");
            return;
        };

        let mut app = match AppState::new(hwnd) {
            Ok(s) => Box::new(s),
            Err(e) => {
                show_error(hwnd, "EzSnip Startup Error", &e);
                let _ = DestroyWindow(hwnd);
                return;
            }
        };

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *app as *mut AppState) as isize);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        app.cleanup();
    }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let _ = &*(lparam.0 as *const CREATESTRUCTW);
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // EmptyClipboard can synchronously notify this owner during a scroll commit.
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_DESTROYCLIPBOARD {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *ptr;

    if app.scroll.is_some() && app.scroll_message(msg, wparam.0) {
        return LRESULT(0);
    }
    match msg {
        WM_HOTKEY_TRIGGER => {
            app.start_normal_capture(app.settings.last_capture_mode);
            LRESULT(0)
        }
        WM_HOTKEY_BATCH => {
            log_info("hotkey", "received append shortcut");
            app.start_batch_capture(app.settings.last_capture_mode);
            LRESULT(0)
        }
        WM_COMPOSE_DONE => {
            if lparam.0 != 0 {
                let output = Box::from_raw(lparam.0 as *mut ComposeJobOutput);
                app.handle_compose_done(*output);
            }
            LRESULT(0)
        }
        WM_ACTIVATE_COLLECTION => {
            app.open_collection(CollectionTab::History, None);
            LRESULT(0)
        }
        WM_NOTIFICATION_ACTION => {
            log_info("notification", &format!("received action {}", wparam.0));
            let action = wparam.0;
            let item_id = lparam.0 as u64;
            match action {
                NOTIFY_ACTION_PREVIEW => app.open_collection(CollectionTab::History, Some(item_id)),
                NOTIFY_ACTION_SAVE => app.save_item_png(item_id),
                NOTIFY_ACTION_COLLECTION => {
                    let tab = if item_id == 0 && !app.batch.borrow().is_empty() {
                        CollectionTab::Batch
                    } else {
                        CollectionTab::History
                    };
                    app.open_collection(tab, None);
                }
                NOTIFY_ACTION_UNDO_BATCH => app.undo_last_batch(),
                NOTIFY_ACTION_NEW_BATCH => {
                    let current = app.batch.borrow().generation();
                    if current == item_id {
                        app.new_batch(true);
                    } else {
                        log_info("batch", "Ignored stale notification");
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_BATCH_UI_ACTION => {
            log_info("collection", &format!("received batch action {}", wparam.0));
            match wparam.0 {
                BATCH_UI_UNDO => app.undo_last_batch(),
                BATCH_UI_NEW => app.new_batch(false),
                BATCH_UI_LAYOUT_GRID => app.set_batch_layout(BatchLayout::SmartGrid),
                BATCH_UI_LAYOUT_VERT => app.set_batch_layout(BatchLayout::Vertical),
                BATCH_UI_LAYOUT_HORIZ => app.set_batch_layout(BatchLayout::Horizontal),
                BATCH_UI_OPEN_SETTINGS => app.open_settings(),
                BATCH_UI_OPEN_BATCH_LIMIT => app.open_settings_section(SECTION_LIMITS),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SETTINGS_APPLIED => {
            app.apply_settings();
            LRESULT(0)
        }
        WM_COLLECTION_CHANGED => {
            app.refresh_tooltip();
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app.theme = Theme::from_settings(&app.settings);
            app.collection_window.refresh_if_open(
                app.theme,
                app.settings.batch_layout,
                app.settings.max_batch_items,
            );
            LRESULT(0)
        }
        WM_TRAYICON => {
            let event = lparam.0 as u32;
            if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                app.open_collection(CollectionTab::History, None);
            } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                let hist_count = app.collection.borrow().len();
                let batch_count = app.batch.borrow().len();
                let has_any = app.last_capture.is_some() || hist_count > 0;
                show_tray_menu(
                    hwnd,
                    app.settings.intercept_win_shift_s,
                    app.settings.intercept_win_shift_a,
                    app.hotkey_available,
                    has_any,
                    hist_count,
                    batch_count,
                );
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                IDM_CAPTURE_BATCH => app.start_batch_capture(app.settings.last_capture_mode),
                IDM_CAPTURE_REGION => app.start_normal_capture(CaptureMode::Region),
                IDM_CAPTURE_WINDOW => app.start_normal_capture(CaptureMode::Window),
                IDM_CAPTURE_FULLSCREEN => app.start_normal_capture(CaptureMode::Fullscreen),
                IDM_OPEN_COLLECTION => app.open_collection(CollectionTab::History, None),
                IDM_NEW_BATCH => {
                    log_info("tray", "received New Batch");
                    app.new_batch(false)
                }
                IDM_NEW_SESSION => app.new_session(),
                IDM_SAVE_LAST_PNG => {
                    if app.last_capture.is_some() {
                        app.save_last_png();
                    } else {
                        let last_id = app.collection.borrow().items().last().map(|i| i.id);
                        if let Some(id) = last_id {
                            app.save_item_png(id);
                        }
                    }
                }
                IDM_TOGGLE_HOTKEY => app.toggle_hotkey_s(),
                IDM_TOGGLE_HOTKEY_A => app.toggle_hotkey_a(),
                IDM_SETTINGS => app.open_settings(),
                IDM_ABOUT => show_about(hwnd),
                IDM_EXIT => {
                    app.cleanup();
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            app.cleanup();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::{should_accept_compose_result, should_activate_existing_instance};

    #[test]
    fn stale_compose_worker_results_are_rejected_after_reset_or_newer_job() {
        assert!(should_accept_compose_result(5, 10, 5, 10));
        // Stale job ID
        assert!(!should_accept_compose_result(6, 10, 5, 10));
        // Stale batch generation (e.g. New Batch or Undo occurred while worker was in flight)
        assert!(!should_accept_compose_result(5, 11, 5, 10));
    }

    #[test]
    fn minimized_launch_suppresses_existing_instance_activation() {
        assert!(should_activate_existing_instance(["EzSnip.exe"]));
        assert!(!should_activate_existing_instance([
            "EzSnip.exe",
            "--minimized"
        ]));
    }
}
#[cfg(test)]
#[test]
fn new_batch_dispatch_from_both_windows() {
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, HWND_MESSAGE, PM_REMOVE};
    let base = std::env::temp_dir().join(format!(
        "ez-dispatch-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    unsafe {
        let name = to_wide_null("EzSnipDispatchTest");
        let module = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        let hwnd = CreateWindowExW(
            Default::default(),
            wc.lpszClassName,
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            module,
            None,
        )
        .unwrap();
        let mut app = test_app(hwnd, &base);
        for (i, id) in [WM_NOTIFICATION_ACTION, WM_BATCH_UI_ACTION]
            .into_iter()
            .enumerate()
        {
            for _ in 0..4 {
                app.batch
                    .borrow_mut()
                    .append_capture(
                        &CapturedImage {
                            width: 2,
                            height: 2,
                            bgra: vec![255; 16],
                        },
                        "test".into(),
                    )
                    .unwrap();
            }
            let generation = app.batch.borrow().generation();
            if i == 0 {
                ui::notification::post_new_batch(hwnd, generation);
            } else {
                ui::collection_window::post_batch_action(hwnd, BATCH_UI_NEW);
            }
            let mut msg = MSG::default();
            assert!(PeekMessageW(&mut msg, hwnd, id, id, PM_REMOVE).as_bool());
            DispatchMessageW(&msg);
            assert_eq!(app.batch.borrow().len(), usize::from(i == 0));
            assert_eq!(app.batch.borrow().generation(), generation + 1);
            assert_eq!(app.compose_job_seq, i + 2);
            if i == 0 {
                ui::notification::post_new_batch(hwnd, generation);
                assert!(PeekMessageW(&mut msg, hwnd, id, id, PM_REMOVE).as_bool());
                DispatchMessageW(&msg);
                assert_eq!(app.batch.borrow().generation(), generation + 1);
                app.handle_compose_done(ComposeJobOutput {
                    clipboard_seq: 0,
                    job_id: app.compose_job_seq,
                    batch_gen: generation,
                    show_notification: false,
                    copy_clipboard: false,
                    result: Ok(CompositionResult {
                        pages: vec![CapturedImage {
                            width: 1,
                            height: 1,
                            bgra: vec![0; 4],
                        }],
                        png: vec![vec![]],
                        total_items: 4,
                        transcript: String::new(),
                    }),
                });
                assert!(app.latest_composition.borrow().is_none());
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd).unwrap();
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "manual perf probe"]
fn release_perf_probe() {
    let t_cap = std::time::Instant::now();
    let snap = capture_virtual_screen().unwrap();
    let cap_ms = t_cap.elapsed().as_secs_f64() * 1000.0;

    let sample = snap.image.scaled_to_fit(1280, 720);
    let imgs = vec![sample.clone(), sample.clone(), sample.clone(), sample];
    let t_cmp = std::time::Instant::now();
    let res =
        compose::compose_images(&imgs, BatchLayout::SmartGrid, &ComposeConfig::default()).unwrap();
    let cmp_ms = t_cmp.elapsed().as_secs_f64() * 1000.0;
    println!(
        "PERF capture_ms={cap_ms:.2} virtual={}x{} compose_4x720p_ms={cmp_ms:.2} out={}x{}",
        snap.image.width, snap.image.height, res.pages[0].width, res.pages[0].height
    );
}

#[test]
fn batch_capacity_blocks_append_without_deleting_or_blocking_new_batch() {
    assert!(!batch_at_capacity(14, 15, false));
    assert!(batch_at_capacity(15, 15, false));
    assert!(batch_at_capacity(20, 10, false));
    assert!(!batch_at_capacity(15, 15, true));
    assert!(!batch_at_capacity(20, 10, true));
}

#[test]
fn lowering_batch_limit_never_deletes_existing_captures_and_stays_independent_of_history() {
    let root = std::env::temp_dir().join(format!("ezsnip_limit_iso_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut batch = BatchStore::open_or_create(root.join("batches")).unwrap();
    let mut hist =
        SessionCollection::open_or_create(root.join("sessions"), 8, 32, 32, None).unwrap();

    let img = CapturedImage {
        width: 2,
        height: 2,
        bgra: vec![42; 16],
    };
    for i in 0..8 {
        batch.append_capture(&img, format!("00:0{i}")).unwrap();
    }
    for i in 0..4 {
        hist.add_capture(&img, format!("01:0{i}")).unwrap();
    }

    assert!(batch_at_capacity(batch.len(), 5, false));
    assert_eq!(batch.len(), 8);

    let pruned = hist.set_max_items(Some(2));
    assert_eq!(pruned, 2);
    assert_eq!(hist.len(), 2);
    assert_eq!(batch.len(), 8);

    let _ = std::fs::remove_dir_all(&root);
}
#[cfg(test)]
unsafe fn test_app(hwnd: HWND, base: &std::path::Path) -> Box<AppState> {
    let mut app = Box::new(AppState {
        hwnd,
        tray: None,
        hook: None,
        hotkey_available: false,
        last_capture: None,
        capturing: false,
        scroll: None,
        theme: Theme::from_system(),
        settings: AppSettings::default(),
        collection: Rc::new(RefCell::new(
            SessionCollection::open_or_create(base.join("history"), 10, 32, 32, None).unwrap(),
        )),
        batch: Rc::new(RefCell::new(
            BatchStore::open_or_create(base.to_path_buf()).unwrap(),
        )),
        latest_composition: Rc::new(RefCell::new(None)),
        compose_job_seq: 0,
        notifications: NotificationManager::new(),
        collection_window: CollectionWindowManager::new(),
        settings_window: SettingsWindowManager::new(),
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *app as *mut AppState) as isize);

    app
}
#[test]
fn internal_drag_starts_deferred_scroll_session() {
    use windows::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;
    let base = std::env::temp_dir().join(format!("ez-scroll-dispatch-{}", std::process::id()));
    unsafe {
        let hwnd = CreateWindowExW(
            Default::default(),
            windows::core::w!("STATIC"),
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            None,
            None,
        )
        .unwrap();
        let mut app = test_app(hwnd, &base);
        app.settings.last_capture_mode = CaptureMode::Window;
        for cycle in 0..6 {
            let result = ui::overlay::queued_scroll_drag(cycle);
            assert!(result.new_batch);
            app.finish_batch_overlay(Ok((Some(result), CaptureMode::Window)));
            assert!(app.capturing && app.scroll.is_some());
            assert!(app.batch.borrow().is_empty());
            scroll::exercise_finish(&mut app, cycle % 2 == 0);
            assert!(!app.capturing && app.scroll.is_none());
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(app);
        DestroyWindow(hwnd).unwrap();
    }
    std::fs::remove_dir_all(base).unwrap();
}
