use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_TRAYICON: u32 = WM_APP + 1;
pub const WM_HOTKEY_TRIGGER: u32 = WM_APP + 2;

pub const IDM_CAPTURE_REGION: usize = 1001;
pub const IDM_CAPTURE_WINDOW: usize = 1002;
pub const IDM_CAPTURE_FULLSCREEN: usize = 1003;
pub const IDM_SAVE_LAST_PNG: usize = 1004;
pub const IDM_TOGGLE_HOTKEY: usize = 1005;
pub const IDM_EXIT: usize = 1006;
pub const IDM_OPEN_COLLECTION: usize = 1007;
pub const IDM_NEW_SESSION: usize = 1008;
pub const IDM_CAPTURE_BATCH: usize = 1009;
pub const IDM_TOGGLE_HOTKEY_A: usize = 1010;
pub const IDM_NEW_BATCH: usize = 1011;
pub const IDM_SETTINGS: usize = 1012;
pub const IDM_ABOUT: usize = 1013;

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Loads the embedded original EzSnip icon resource, falling back to an in-memory icon.
pub fn create_tray_icon() -> Option<HICON> {
    unsafe {
        if let Ok(hinst) = windows::Win32::System::LibraryLoader::GetModuleHandleW(None) {
            if let Ok(icon) = windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                hinst,
                PCWSTR(std::ptr::without_provenance::<u16>(1)),
            ) {
                if !icon.is_invalid() {
                    return Some(icon);
                }
            }
        }
    }
    const W: usize = 16;
    const H: usize = 16;
    let mut color_pixels = vec![0u8; W * H * 4];
    let mask_pixels = [0u8; (W * H) / 8];

    for y in 0..H {
        for x in 0..W {
            let idx = (y * W + x) * 4;
            let on_border = x == 1 || x == W - 2 || y == 1 || y == H - 2;
            let in_corner = (x <= 4 || x >= W - 5) && (y <= 4 || y >= H - 5) && on_border;
            let in_center = (6..=9).contains(&x) && (6..=9).contains(&y);

            if in_corner {
                // Bright cyan accent corners (BGRA)
                color_pixels[idx] = 0xF8;
                color_pixels[idx + 1] = 0xBD;
                color_pixels[idx + 2] = 0x38;
                color_pixels[idx + 3] = 0xFF;
            } else if on_border {
                // Windows blue frame
                color_pixels[idx] = 0xD4;
                color_pixels[idx + 1] = 0x78;
                color_pixels[idx + 2] = 0x00;
                color_pixels[idx + 3] = 0xFF;
            } else if in_center {
                color_pixels[idx] = 0xFF;
                color_pixels[idx + 1] = 0xFF;
                color_pixels[idx + 2] = 0xFF;
                color_pixels[idx + 3] = 0xFF;
            } else {
                // Dark slate fill
                color_pixels[idx] = 0x2A;
                color_pixels[idx + 1] = 0x22;
                color_pixels[idx + 2] = 0x1E;
                color_pixels[idx + 3] = 0xEE;
            }
        }
    }

    unsafe {
        use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
        let hbm_color = CreateBitmap(
            W as i32,
            H as i32,
            1,
            32,
            Some(color_pixels.as_ptr() as *const std::ffi::c_void),
        );
        let hbm_mask = CreateBitmap(
            W as i32,
            H as i32,
            1,
            1,
            Some(mask_pixels.as_ptr() as *const std::ffi::c_void),
        );

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };

        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        icon
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon: Option<HICON>,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, tooltip: &str) -> Result<Self, String> {
        let hicon = create_tray_icon();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE
                | NIF_TIP
                | if hicon.is_some() {
                    NIF_ICON
                } else {
                    Default::default()
                },
            uCallbackMessage: WM_TRAYICON,
            hIcon: hicon.unwrap_or_default(),
            ..Default::default()
        };

        let tip_wide = to_wide_null(tooltip);
        let copy_len = tip_wide.len().min(nid.szTip.len());
        nid.szTip[..copy_len].copy_from_slice(&tip_wide[..copy_len]);
        if copy_len == nid.szTip.len() {
            nid.szTip[nid.szTip.len() - 1] = 0;
        }

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        if !ok {
            if let Some(icon) = hicon {
                unsafe {
                    let _ = DestroyIcon(icon);
                }
            }
            return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
        }

        Ok(Self {
            hwnd,
            hicon,
            added: true,
        })
    }

    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.added {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        let tip_wide = to_wide_null(tooltip);
        let copy_len = tip_wide.len().min(nid.szTip.len());
        nid.szTip[..copy_len].copy_from_slice(&tip_wide[..copy_len]);
        if copy_len == nid.szTip.len() {
            nid.szTip[nid.szTip.len() - 1] = 0;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if let Some(icon) = self.hicon.take() {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

pub fn show_tray_menu(
    hwnd: HWND,
    hotkey_s_enabled: bool,
    hotkey_a_enabled: bool,
    hotkey_available: bool,
    has_last_capture: bool,
    session_count: usize,
    batch_count: usize,
) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };

        let batch_lbl = to_wide_null("Batch Capture (Win+Shift+A)");
        let region_lbl = to_wide_null("Capture Region");
        let window_lbl = to_wide_null("Capture Window");
        let full_lbl = to_wide_null("Capture Fullscreen");
        let collection_lbl = to_wide_null(&format!(
            "Open Collection ({} / Batch {})\t(Click Tray)",
            session_count, batch_count
        ));
        let new_batch_lbl = to_wide_null("New Batch (Archive Current)");
        let new_session_lbl = to_wide_null("New History Session");
        let save_lbl = to_wide_null("Save Last Capture as PNG...");
        let hotkey_a_lbl = if hotkey_available {
            to_wide_null("Shortcut: Win+Shift+A (Batch)")
        } else {
            to_wide_null("Shortcut: Win+Shift+A (Hook Unavailable)")
        };
        let hotkey_s_lbl = if hotkey_available {
            to_wide_null("Replace Win+Shift+S (Normal Capture)")
        } else {
            to_wide_null("Replace Win+Shift+S (Hook Unavailable)")
        };
        let exit_lbl = to_wide_null("Exit EzSnip");

        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_CAPTURE_BATCH,
            PCWSTR(batch_lbl.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_CAPTURE_REGION,
            PCWSTR(region_lbl.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_CAPTURE_WINDOW,
            PCWSTR(window_lbl.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_CAPTURE_FULLSCREEN,
            PCWSTR(full_lbl.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_OPEN_COLLECTION,
            PCWSTR(collection_lbl.as_ptr()),
        );
        let new_batch_flags = if batch_count > 0 {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };
        let _ = AppendMenuW(
            menu,
            new_batch_flags,
            IDM_NEW_BATCH,
            PCWSTR(new_batch_lbl.as_ptr()),
        );
        let new_sess_flags = if session_count > 0 {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };
        let _ = AppendMenuW(
            menu,
            new_sess_flags,
            IDM_NEW_SESSION,
            PCWSTR(new_session_lbl.as_ptr()),
        );

        let save_flags = if has_last_capture {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };
        let _ = AppendMenuW(
            menu,
            save_flags,
            IDM_SAVE_LAST_PNG,
            PCWSTR(save_lbl.as_ptr()),
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let hotkey_a_flags = if !hotkey_available {
            MF_STRING | MF_GRAYED | MF_UNCHECKED
        } else if hotkey_a_enabled {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let _ = AppendMenuW(
            menu,
            hotkey_a_flags,
            IDM_TOGGLE_HOTKEY_A,
            PCWSTR(hotkey_a_lbl.as_ptr()),
        );

        let hotkey_s_flags = if !hotkey_available {
            MF_STRING | MF_GRAYED | MF_UNCHECKED
        } else if hotkey_s_enabled {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let _ = AppendMenuW(
            menu,
            hotkey_s_flags,
            IDM_TOGGLE_HOTKEY,
            PCWSTR(hotkey_s_lbl.as_ptr()),
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let settings_lbl = to_wide_null("Settings...");
        let about_lbl = to_wide_null("About EzSnip...");
        let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, PCWSTR(settings_lbl.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, IDM_ABOUT, PCWSTR(about_lbl.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, PCWSTR(exit_lbl.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }
}

/// Opens a native Windows Save File dialog for lossless PNG export.
pub fn save_png_dialog(owner: HWND) -> Option<PathBuf> {
    save_dialog(owner, false)
}
pub fn save_dialog(owner: HWND, text: bool) -> Option<PathBuf> {
    choose_path(owner, text, false)
}
pub fn save_pages_dialog(owner: HWND) -> Option<PathBuf> {
    choose_path(owner, false, true)
}
fn choose_path(owner: HWND, text: bool, pages: bool) -> Option<PathBuf> {
    let ext = if text { "txt" } else { "png" };
    let lt = unsafe { GetLocalTime() };
    let default_name = format!(
        "EzSnip_{:04}{:02}{:02}_{:02}{:02}{:02}.{ext}",
        lt.wYear, lt.wMonth, lt.wDay, lt.wHour, lt.wMinute, lt.wSecond
    );

    let mut file_buf = vec![0u16; 1024];
    let name_wide: Vec<u16> = default_name.encode_utf16().collect();
    let copy_len = name_wide.len().min(file_buf.len() - 1);
    file_buf[..copy_len].copy_from_slice(&name_wide[..copy_len]);

    // Double-null-terminated filter string
    let filter: Vec<u16> = if text {
        "OCR text (*.txt)\0*.txt\0\0"
    } else {
        "PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0\0"
    }
    .encode_utf16()
    .collect();
    let def_ext = to_wide_null(ext);
    let title = to_wide_null(if pages {
        "Save all PNGs in a new <name>_pages folder"
    } else if text {
        "Export recognized words (may contain errors)"
    } else {
        "Save Screenshot as Lossless PNG"
    });

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !ok {
        return None;
    }

    let end = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..end]);
    if path_str.is_empty() {
        None
    } else {
        Some(PathBuf::from(path_str))
    }
}
