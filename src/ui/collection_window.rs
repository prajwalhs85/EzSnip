use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC,
    InvalidateRect, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor,
    StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HALFTONE, HBITMAP, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, IsWindow,
    LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, IDC_HAND,
    SW_RESTORE, SW_SHOW, WM_APP, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SIZE, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

use crate::batch::BatchStore;
use crate::capture::CapturedImage;
use crate::clipboard::copy_image_to_clipboard;
use crate::collection::SessionCollection;
use crate::compose::{compose_from_paths, BatchLayout, ComposeConfig, CompositionResult};
use crate::ui::theme::{apply_native_window_theme, Theme, UiConfig};
use crate::ui::tray::{save_png_dialog, to_wide_null};

pub const WM_COLLECTION_CHANGED: u32 = WM_APP + 11;
pub const WM_BATCH_UI_ACTION: u32 = WM_APP + 13;

pub const BATCH_UI_UNDO: usize = 1;
pub const BATCH_UI_NEW: usize = 2;
pub const BATCH_UI_LAYOUT_GRID: usize = 3;
pub const BATCH_UI_LAYOUT_VERT: usize = 4;
pub const BATCH_UI_LAYOUT_HORIZ: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionTab {
    History,
    Batch,
}

const HEADER_H: i32 = 52;
const SIDEBAR_W: i32 = 260;
const CARD_H: i32 = 78;
const CARD_GAP: i32 = 8;

const BTN_TAB_HISTORY: usize = 1;
const BTN_TAB_BATCH: usize = 2;
const BTN_MOVE_UP: usize = 3;
const BTN_MOVE_DOWN: usize = 4;
const BTN_DELETE: usize = 5;
const BTN_CLEAR: usize = 6;
const BTN_NEW_SESSION: usize = 7;
const BTN_COPY: usize = 8;
const BTN_SAVE_PNG: usize = 9;
const BTN_COMBINE_COPY: usize = 10;
const BTN_COMBINE_SAVE: usize = 11;
const BTN_CLEAR_SEL: usize = 12;
const BTN_LAYOUT_GRID: usize = 13;
const BTN_LAYOUT_VERT: usize = 14;
const BTN_LAYOUT_HORIZ: usize = 15;
const BTN_BATCH_UNDO: usize = 16;
const BTN_BATCH_NEW: usize = 17;
const BTN_PAGE_PREV: usize = 18;
const BTN_PAGE_NEXT: usize = 19;

struct UiButton {
    id: usize,
    label: String,
    rect: RECT,
    active: bool,
}

const BTN_EXPORT: usize = 20;
const BTN_COPY_NEXT: usize = 21;
const BTN_SAVE_ALL: usize = 22;

fn save_pages(path: &std::path::Path, pages: &[Vec<u8>]) -> Result<String, String> {
    use std::io::Write;
    let mut name = path.file_stem().ok_or("Choose a name")?.to_os_string();
    name.push("_pages");
    let dir = path.with_file_name(name);
    std::fs::create_dir(&dir).map_err(|e| format!("Cannot create folder: {e}"))?;
    for (i, bytes) in pages.iter().enumerate() {
        let file = dir.join(format!("page_{:03}.png", i + 1));
        std::fs::File::create_new(file)
            .and_then(|mut f| f.write_all(bytes))
            .map_err(|e| format!("Saved {i} pages before error: {e}"))?;
    }
    Ok(format!("Saved {} pages in {}", pages.len(), dir.display()))
}
struct CachedPreview {
    bytes: Option<u64>,
    key: u64,
    dc: HDC,
    bmp: HBITMAP,
    w: i32,
    h: i32,
}

impl Drop for CachedPreview {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

const WM_HISTORY_READY: u32 = WM_APP + 20;
struct HistoryJob {
    ids: Vec<u64>,
    layout: BatchLayout,
    save: bool,
    rx: std::sync::mpsc::Receiver<Result<CompositionResult, String>>,
}
struct CollectionWindowState {
    history_job: Option<HistoryJob>,
    history_pages: Option<(Vec<u64>, BatchLayout, CompositionResult, usize)>,
    owner_hwnd: HWND,
    collection: Rc<RefCell<SessionCollection>>,
    batch: Rc<RefCell<BatchStore>>,
    composition: Rc<RefCell<Option<CompositionResult>>>,
    layout: BatchLayout,
    batch_limit: usize,
    tab: CollectionTab,
    theme: Theme,
    selected_id: Option<u64>,
    checked_history_ids: Vec<u64>,
    batch_page_idx: usize,
    scroll_y: i32,
    preview: Option<CachedPreview>,
    status_msg: String,
    hover_btn: Option<usize>,
    buttons: Vec<UiButton>,
    card_rects: Vec<(u64, RECT, RECT)>, // (id, card_rect, checkbox_rect)
    client_w: i32,
    client_h: i32,
    font_bold: HFONT,
    font_regular: HFONT,
}

impl CollectionWindowState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        owner_hwnd: HWND,
        collection: Rc<RefCell<SessionCollection>>,
        batch: Rc<RefCell<BatchStore>>,
        composition: Rc<RefCell<Option<CompositionResult>>>,
        layout: BatchLayout,
        batch_limit: usize,
        initial_tab: CollectionTab,
        theme: Theme,
        initial_select_id: Option<u64>,
    ) -> Self {
        let face = to_wide_null("Segoe UI");
        let font_bold = unsafe {
            CreateFontW(
                -14,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                DEFAULT_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        let font_regular = unsafe {
            CreateFontW(
                -12,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                DEFAULT_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };

        let selected_id =
            initial_select_id.or_else(|| collection.borrow().items().last().map(|item| item.id));

        let mut state = Self {
            owner_hwnd,
            collection,
            batch,
            composition,
            layout,
            batch_limit,
            tab: initial_tab,
            theme,
            selected_id,
            checked_history_ids: Vec::new(),
            batch_page_idx: 0,
            scroll_y: 0,
            preview: None,
            status_msg: String::new(),
            history_job: None,
            history_pages: None,
            hover_btn: None,
            buttons: Vec::new(),
            card_rects: Vec::new(),
            client_w: 980,
            client_h: 640,
            font_bold,
            font_regular,
        };
        state.ensure_valid_selection();
        state.rebuild_layout();
        state.load_selected_preview();
        state
    }

    fn ensure_valid_selection(&mut self) {
        let col = self.collection.borrow();
        let valid = self
            .selected_id
            .is_some_and(|id| col.find_by_id(id).is_some());
        if !valid {
            self.selected_id = col.items().last().map(|i| i.id);
        }
        self.checked_history_ids
            .retain(|id| col.find_by_id(*id).is_some());
    }

    fn load_selected_preview(&mut self) {
        match self.tab {
            CollectionTab::History => {
                let Some(id) = self.selected_id else {
                    self.preview = None;
                    return;
                };
                if self.preview.as_ref().is_some_and(|p| p.key == id) {
                    return;
                }
                let img = match self.collection.borrow().load_full_image(id) {
                    Ok(i) => i,
                    Err(e) => {
                        self.status_msg = e;
                        self.preview = None;
                        return;
                    }
                };
                self.preview = create_dib_dc(&img).map(|(dc, bmp)| CachedPreview {
                    key: id,
                    bytes: self
                        .collection
                        .borrow()
                        .find_by_id(id)
                        .and_then(|i| std::fs::metadata(&i.file_path).ok())
                        .map(|m| m.len()),
                    dc,
                    bmp,
                    w: img.width as i32,
                    h: img.height as i32,
                });
            }
            CollectionTab::Batch => {
                let comp_ref = self.composition.borrow();
                let Some(comp) = comp_ref.as_ref() else {
                    self.preview = None;
                    return;
                };
                if comp.pages.is_empty() {
                    self.preview = None;
                    return;
                }
                if self.batch_page_idx >= comp.pages.len() {
                    self.batch_page_idx = comp.pages.len() - 1;
                }
                let page = &comp.pages[self.batch_page_idx];
                self.preview = create_dib_dc(page).map(|(dc, bmp)| CachedPreview {
                    bytes: Some(comp.png[self.batch_page_idx].len() as u64),
                    key: (self.batch_page_idx as u64) + 1_000_000,
                    dc,
                    bmp,
                    w: page.width as i32,
                    h: page.height as i32,
                });
            }
        }
    }

    fn rebuild_layout(&mut self) {
        self.buttons.clear();
        let hist_count = self.collection.borrow().len();
        let batch_count = self.batch.borrow().len();

        // Top-left tab buttons
        self.buttons.push(UiButton {
            id: BTN_TAB_HISTORY,
            label: format!("History ({hist_count})"),
            rect: RECT {
                left: 12,
                top: 11,
                right: 126,
                bottom: 41,
            },
            active: self.tab == CollectionTab::History,
        });
        self.buttons.push(UiButton {
            id: BTN_TAB_BATCH,
            label: format!("Active Batch ({batch_count}/{})", self.batch_limit),
            rect: RECT {
                left: 132,
                top: 11,
                right: 282,
                bottom: 41,
            },
            active: self.tab == CollectionTab::Batch,
        });

        let right = self.client_w - 14;
        let bar_y = self.client_h - 44;

        match self.tab {
            CollectionTab::History => {
                let specs = [
                    (BTN_NEW_SESSION, "New Session", 92),
                    (BTN_CLEAR, "Clear", 58),
                    (BTN_DELETE, "Delete", 64),
                    (BTN_MOVE_DOWN, "Down", 58),
                    (BTN_MOVE_UP, "Up", 48),
                ];
                let mut cur_right = right;
                for (id, label, w) in specs {
                    self.buttons.push(UiButton {
                        id,
                        label: label.to_string(),
                        rect: RECT {
                            left: cur_right - w,
                            top: 12,
                            right: cur_right,
                            bottom: 40,
                        },
                        active: false,
                    });
                    cur_right -= w + 6;
                }

                if !self.checked_history_ids.is_empty() {
                    self.buttons.push(UiButton {
                        id: BTN_COMBINE_SAVE,
                        label: self
                            .history_pages
                            .as_ref()
                            .filter(|(_, _, c, _)| c.pages.len() > 1)
                            .map(|(_, _, c, i)| format!("Save {}/{}", i + 1, c.pages.len()))
                            .unwrap_or_else(|| "Combine & Save".into()),
                        rect: RECT {
                            left: right - 116,
                            top: bar_y,
                            right,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                    self.buttons.push(UiButton {
                        id: BTN_COMBINE_COPY,
                        label: self
                            .history_pages
                            .as_ref()
                            .filter(|(ids, l, c, _)| {
                                *ids == self.checked_history_ids
                                    && *l == self.layout
                                    && c.pages.len() > 1
                            })
                            .map(|(_, _, c, i)| format!("Copy {}/{}", i + 1, c.pages.len()))
                            .unwrap_or_else(|| {
                                format!("Combine & Copy ({})", self.checked_history_ids.len())
                            }),
                        rect: RECT {
                            left: right - 116 - 8 - 144,
                            top: bar_y,
                            right: right - 116 - 8,
                            bottom: bar_y + 30,
                        },
                        active: true,
                    });
                    self.buttons.push(UiButton {
                        id: BTN_CLEAR_SEL,
                        label: "Clear Sel".to_string(),
                        rect: RECT {
                            left: right - 116 - 8 - 144 - 8 - 76,
                            top: bar_y,
                            right: right - 116 - 8 - 144 - 8,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                } else {
                    self.buttons.push(UiButton {
                        id: BTN_SAVE_PNG,
                        label: "Save PNG...".to_string(),
                        rect: RECT {
                            left: right - 96,
                            top: bar_y,
                            right,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                    self.buttons.push(UiButton {
                        id: BTN_COPY,
                        label: "Copy to Clipboard".to_string(),
                        rect: RECT {
                            left: right - 96 - 8 - 126,
                            top: bar_y,
                            right: right - 96 - 8,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                }
            }
            CollectionTab::Batch => {
                let page_count = self
                    .composition
                    .borrow()
                    .as_ref()
                    .map_or(0, |c| c.pages.len());
                self.batch_page_idx = self.batch_page_idx.min(page_count.saturating_sub(1));
                let specs = [
                    (BTN_BATCH_NEW, "New Batch", 88, false),
                    (BTN_BATCH_UNDO, "Undo Last", 84, false),
                    (
                        BTN_LAYOUT_HORIZ,
                        "Horizontal",
                        82,
                        self.layout == BatchLayout::Horizontal,
                    ),
                    (
                        BTN_LAYOUT_VERT,
                        "Vertical",
                        70,
                        self.layout == BatchLayout::Vertical,
                    ),
                    (
                        BTN_LAYOUT_GRID,
                        "Auto",
                        86,
                        self.layout == BatchLayout::SmartGrid,
                    ),
                ];
                let mut cur_right = right;
                for (id, label, w, active) in specs {
                    self.buttons.push(UiButton {
                        id,
                        label: label.to_string(),
                        rect: RECT {
                            left: cur_right - w,
                            top: 12,
                            right: cur_right,
                            bottom: 40,
                        },
                        active,
                    });
                    cur_right -= w + 6;
                }

                self.buttons.push(UiButton {
                    id: BTN_COMBINE_SAVE,
                    label: "Save Page".into(),
                    rect: RECT {
                        left: right - 116,
                        top: bar_y,
                        right,
                        bottom: bar_y + 30,
                    },
                    active: false,
                });
                self.buttons.push(UiButton {
                    id: BTN_COMBINE_COPY,
                    label: if page_count > 1 {
                        format!("Copy {}/{}", self.batch_page_idx + 1, page_count)
                    } else {
                        "Copy Page".into()
                    },
                    rect: RECT {
                        left: right - 116 - 8 - 122,
                        top: bar_y,
                        right: right - 116 - 8,
                        bottom: bar_y + 30,
                    },
                    active: false,
                });

                if page_count > 1 {
                    let mut p_right = right - 116 - 8 - 122 - 12;

                    self.buttons.push(UiButton {
                        id: BTN_PAGE_NEXT,
                        label: ">".to_string(),
                        rect: RECT {
                            left: p_right - 28,
                            top: bar_y,
                            right: p_right,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                    p_right -= 28 + 4;
                    self.buttons.push(UiButton {
                        id: BTN_PAGE_PREV,
                        label: "<".to_string(),
                        rect: RECT {
                            left: p_right - 28,
                            top: bar_y,
                            right: p_right,
                            bottom: bar_y + 30,
                        },
                        active: false,
                    });
                }
            }
        }

        if self.tab == CollectionTab::Batch
            && self
                .composition
                .borrow()
                .as_ref()
                .is_some_and(|c| !c.transcript.is_empty())
        {
            self.buttons.push(UiButton {
                id: BTN_EXPORT,
                label: "Export OCR".into(),
                active: false,
                rect: RECT {
                    left: right - 110,
                    right,
                    top: HEADER_H + 5,
                    bottom: HEADER_H + 33,
                },
            });
        }
        if self.multiple_pages() {
            for (i, (id, label)) in [
                (BTN_COPY_NEXT, "Copy Next Page"),
                (BTN_SAVE_ALL, "Save All Pages"),
            ]
            .into_iter()
            .enumerate()
            {
                let left = SIDEBAR_W + 16 + i as i32 * 144;
                self.buttons.push(UiButton {
                    id,
                    label: label.into(),
                    active: i == 0,
                    rect: RECT {
                        left,
                        top: bar_y - 36,
                        right: left + 136,
                        bottom: bar_y - 6,
                    },
                });
            }
        }
        // Sidebar card rectangles
        self.card_rects.clear();
        let mut y = HEADER_H + 10 - self.scroll_y;
        match self.tab {
            CollectionTab::History => {
                let col = self.collection.borrow();
                for item in col.items() {
                    let card_rect = RECT {
                        left: 12,
                        top: y,
                        right: SIDEBAR_W - 12,
                        bottom: y + CARD_H,
                    };
                    let chk_rect = RECT {
                        left: card_rect.left + 6,
                        top: card_rect.top + 28,
                        right: card_rect.left + 26,
                        bottom: card_rect.top + 48,
                    };
                    self.card_rects.push((item.id, card_rect, chk_rect));
                    y += CARD_H + CARD_GAP;
                }
            }
            CollectionTab::Batch => {
                let b = self.batch.borrow();
                for item in b.items() {
                    let card_rect = RECT {
                        left: 12,
                        top: y,
                        right: SIDEBAR_W - 12,
                        bottom: y + CARD_H,
                    };
                    self.card_rects.push((
                        item.id,
                        card_rect,
                        RECT {
                            left: 0,
                            top: 0,
                            right: 0,
                            bottom: 0,
                        },
                    ));
                    y += CARD_H + CARD_GAP;
                }
            }
        }
    }

    fn clamp_scroll(&mut self) {
        let count = match self.tab {
            CollectionTab::History => self.collection.borrow().len(),
            CollectionTab::Batch => self.batch.borrow().len(),
        } as i32;
        let content_h = count * (CARD_H + CARD_GAP) + 12;
        let view_h = (self.client_h - HEADER_H).max(1);
        let max_scroll = (content_h - view_h).max(0);
        self.scroll_y = self.scroll_y.clamp(0, max_scroll);
    }

    fn notify_owner(&self) {
        unsafe {
            let _ = PostMessageW(self.owner_hwnd, WM_COLLECTION_CHANGED, WPARAM(0), LPARAM(0));
        }
    }

    fn notify_batch_action(&self, action: usize) {
        post_batch_action(self.owner_hwnd, action);
    }

    fn multiple_pages(&self) -> bool {
        match self.tab {
            CollectionTab::Batch => self
                .composition
                .borrow()
                .as_ref()
                .is_some_and(|c| c.pages.len() > 1),
            CollectionTab::History => self.history_pages.as_ref().is_some_and(|(ids, l, c, _)| {
                *ids == self.checked_history_ids && *l == self.layout && c.pages.len() > 1
            }),
        }
    }
    fn save_all(&mut self, hwnd: HWND) {
        let generation = self.batch.borrow().generation();
        let Some(path) = crate::ui::tray::save_pages_dialog(hwnd) else {
            return;
        };
        if self.tab == CollectionTab::Batch && generation != self.batch.borrow().generation() {
            self.status_msg = "Batch changed. Choose Save All Pages again.".into();
            return;
        }
        let batch = self.composition.borrow();
        let comp = match self.tab {
            CollectionTab::Batch => batch.as_ref(),
            CollectionTab::History => self.history_pages.as_ref().map(|(_, _, c, _)| c),
        };
        if let Some(c) = comp {
            self.status_msg = save_pages(&path, &c.png).unwrap_or_else(|e| e);
        }
    }
    fn output_page(&mut self, hwnd: HWND, save: bool) {
        let path = if save {
            let Some(p) = save_png_dialog(hwnd) else {
                return;
            };
            Some(p)
        } else {
            None
        };
        let batch = self.composition.borrow();
        let (comp, index) = if self.tab == CollectionTab::Batch {
            let Some(c) = batch.as_ref() else {
                self.status_msg = "No completed batch yet".into();
                return;
            };
            (c, self.batch_page_idx)
        } else {
            let Some((_, _, c, i)) = &mut self.history_pages else {
                return;
            };
            (&*c, *i)
        };
        let Some(page) = comp.pages.get(index) else {
            return;
        };
        let count = comp.pages.len();
        let result = if let Some(path) = path {
            std::fs::write(&path, &comp.png[index]).map_err(|e| e.to_string())
        } else {
            copy_image_to_clipboard(page)
        };
        self.status_msg = match result {
            Ok(()) => {
                if self.tab == CollectionTab::History {
                    if let Some((_, _, _, i)) = &mut self.history_pages {
                        *i = (index + 1) % count;
                    }
                }
                format!(
                    "{} page {}/{}",
                    if save { "Saved" } else { "Copied" },
                    index + 1,
                    count
                )
            }
            Err(e) => e,
        };
    }

    fn combine(&mut self, hwnd: HWND, save: bool) {
        if self.tab == CollectionTab::Batch
            || self
                .history_pages
                .as_ref()
                .is_some_and(|(ids, l, _, _)| *ids == self.checked_history_ids && *l == self.layout)
        {
            self.output_page(hwnd, save);
            return;
        }
        self.history_pages = None;
        let paths: Vec<_> = self
            .collection
            .borrow()
            .items()
            .iter()
            .filter(|i| self.checked_history_ids.contains(&i.id))
            .map(|i| i.file_path.clone())
            .collect();
        let layout = self.layout;
        let (tx, rx) = std::sync::mpsc::channel();
        self.history_job = Some(HistoryJob {
            ids: self.checked_history_ids.clone(),
            layout,
            save,
            rx,
        });
        self.status_msg = "Composing selection…".into();
        let raw = hwnd.0 as isize;
        let ticket = crate::compose::worker::invalidate_history();
        crate::compose::worker::submit(true, move || {
            if tx
                .send(compose_from_paths(
                    &paths,
                    layout,
                    &ComposeConfig::default(),
                    Some(ticket),
                ))
                .is_ok()
            {
                unsafe {
                    let _ = PostMessageW(
                        HWND(raw as *mut c_void),
                        WM_HISTORY_READY,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    fn handle_button(&mut self, hwnd: HWND, btn_id: usize) {
        if matches!(
            btn_id,
            BTN_MOVE_UP
                | BTN_MOVE_DOWN
                | BTN_DELETE
                | BTN_CLEAR
                | BTN_NEW_SESSION
                | BTN_CLEAR_SEL
                | BTN_TAB_BATCH
        ) {
            self.history_pages = None;
            self.history_job = None;
            crate::compose::worker::invalidate_history();
        }
        match btn_id {
            BTN_SAVE_ALL => self.save_all(hwnd),
            BTN_COPY_NEXT => {
                if self.tab == CollectionTab::History {
                    self.output_page(hwnd, false);
                } else {
                    let count = self
                        .composition
                        .borrow()
                        .as_ref()
                        .map_or(0, |c| c.pages.len());
                    if count > 1 {
                        self.batch_page_idx = (self.batch_page_idx + 1) % count;
                        self.preview = None;
                        self.load_selected_preview();
                        self.output_page(hwnd, false);
                    }
                }
            }
            BTN_EXPORT => {
                if let Some(path) = crate::ui::tray::save_dialog(hwnd, true) {
                    if let Some(comp) = self.composition.borrow().as_ref() {
                        self.status_msg = match std::fs::write(path, &comp.transcript) {
                            Ok(()) => "OCR text saved".into(),
                            Err(e) => e.to_string(),
                        };
                    }
                }
            }
            BTN_TAB_HISTORY => {
                self.tab = CollectionTab::History;
                self.scroll_y = 0;
                self.preview = None;
                self.load_selected_preview();
            }
            BTN_TAB_BATCH => {
                self.tab = CollectionTab::Batch;
                self.scroll_y = 0;
                self.preview = None;
                self.load_selected_preview();
            }
            BTN_MOVE_UP => {
                if let Some(id) = self.selected_id {
                    if self.collection.borrow_mut().move_item(id, -1) {
                        self.status_msg = "Moved item earlier".to_string();
                        self.notify_owner();
                    }
                }
            }
            BTN_MOVE_DOWN => {
                if let Some(id) = self.selected_id {
                    if self.collection.borrow_mut().move_item(id, 1) {
                        self.status_msg = "Moved item later".to_string();
                        self.notify_owner();
                    }
                }
            }
            BTN_DELETE => {
                if let Some(id) = self.selected_id {
                    if self.collection.borrow_mut().delete_item(id) {
                        self.preview = None;
                        self.ensure_valid_selection();
                        self.load_selected_preview();
                        self.status_msg = "Deleted capture from history".to_string();
                        self.notify_owner();
                    }
                }
            }
            BTN_CLEAR => {
                self.collection.borrow_mut().clear();
                self.selected_id = None;
                self.checked_history_ids.clear();
                self.preview = None;
                self.scroll_y = 0;
                self.status_msg = "Cleared history session".to_string();
                self.notify_owner();
            }
            BTN_NEW_SESSION => match self.collection.borrow_mut().new_session() {
                Ok(()) => {
                    self.selected_id = None;
                    self.checked_history_ids.clear();
                    self.preview = None;
                    self.scroll_y = 0;
                    self.status_msg = "Started new history session".to_string();
                    self.notify_owner();
                }
                Err(e) => self.status_msg = e,
            },
            BTN_CLEAR_SEL => {
                self.checked_history_ids.clear();
            }
            BTN_COPY => {
                if let Some(id) = self.selected_id {
                    match self
                        .collection
                        .borrow()
                        .load_full_image(id)
                        .and_then(|img| copy_image_to_clipboard(&img))
                    {
                        Ok(()) => self.status_msg = format!("Copied #{} to clipboard", id),
                        Err(e) => self.status_msg = format!("Clipboard error: {e}"),
                    }
                }
            }
            BTN_SAVE_PNG => {
                if let Some(id) = self.selected_id {
                    if let Some(path) = save_png_dialog(hwnd) {
                        match self
                            .collection
                            .borrow()
                            .load_full_image(id)
                            .and_then(|img| img.save_png(&path))
                        {
                            Ok(()) => self.status_msg = format!("Saved PNG: {}", path.display()),
                            Err(e) => self.status_msg = format!("Save error: {e}"),
                        }
                    }
                }
            }
            BTN_LAYOUT_GRID => {
                self.layout = BatchLayout::SmartGrid;
                self.notify_batch_action(BATCH_UI_LAYOUT_GRID);
            }
            BTN_LAYOUT_VERT => {
                self.layout = BatchLayout::Vertical;
                self.notify_batch_action(BATCH_UI_LAYOUT_VERT);
            }
            BTN_LAYOUT_HORIZ => {
                self.layout = BatchLayout::Horizontal;
                self.notify_batch_action(BATCH_UI_LAYOUT_HORIZ);
            }
            BTN_BATCH_UNDO => {
                self.notify_batch_action(BATCH_UI_UNDO);
            }
            BTN_BATCH_NEW => {
                self.notify_batch_action(BATCH_UI_NEW);
            }
            BTN_PAGE_PREV => {
                if self.batch_page_idx > 0 {
                    self.batch_page_idx -= 1;
                    self.preview = None;
                    self.load_selected_preview();
                }
            }
            BTN_PAGE_NEXT => {
                let total = self
                    .composition
                    .borrow()
                    .as_ref()
                    .map(|c| c.pages.len())
                    .unwrap_or(0);
                if self.batch_page_idx + 1 < total {
                    self.batch_page_idx += 1;
                    self.preview = None;
                    self.load_selected_preview();
                }
            }
            BTN_COMBINE_COPY | BTN_COMBINE_SAVE => self.combine(hwnd, btn_id == BTN_COMBINE_SAVE),
            _ => {}
        }
        self.clamp_scroll();
        self.rebuild_layout();
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    unsafe fn paint(&mut self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let w = self.client_w.max(1);
        let h = self.client_h.max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        let bg_brush = CreateSolidBrush(self.theme.bg);
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(mem_dc, &full, bg_brush);
        let _ = DeleteObject(bg_brush);

        let sb_brush = CreateSolidBrush(self.theme.surface);
        let sb_rect = RECT {
            left: 0,
            top: HEADER_H,
            right: SIDEBAR_W,
            bottom: h,
        };
        FillRect(mem_dc, &sb_rect, sb_brush);
        let _ = DeleteObject(sb_brush);

        let _ = SetBkMode(mem_dc, TRANSPARENT);

        match self.tab {
            CollectionTab::History => self.paint_history_cards(mem_dc, h),
            CollectionTab::Batch => self.paint_batch_cards(mem_dc, h),
        }

        // Header bar
        let hdr_brush = CreateSolidBrush(self.theme.surface);
        let hdr_rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: HEADER_H,
        };
        FillRect(mem_dc, &hdr_rect, hdr_brush);
        let _ = DeleteObject(hdr_brush);

        // Preview pane
        if let Some(pv) = &self.preview {
            let (count, index, total) = if self.tab == CollectionTab::Batch {
                self.composition.borrow().as_ref().map_or((0, 0, 0), |c| {
                    (c.total_items, self.batch_page_idx + 1, c.pages.len())
                })
            } else {
                (1, 1, 1)
            };
            let size = pv.bytes.map_or_else(|| "?".into(), |n| n.to_string());
            let mut summary: Vec<_> = format!(
                "{}×{}  •  {size} B PNG  •  {count} captures  •  Page {index}/{total}",
                pv.w, pv.h
            )
            .encode_utf16()
            .collect();
            let mut header = RECT {
                left: SIDEBAR_W + 16,
                right: w - 130,
                top: HEADER_H + 5,
                bottom: HEADER_H + 33,
            };
            let font = SelectObject(mem_dc, self.font_regular);
            let _ = SetTextColor(mem_dc, self.theme.text_primary);
            let _ = DrawTextW(
                mem_dc,
                &mut summary,
                &mut header,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(mem_dc, font);
        }
        let pv_rect = RECT {
            left: SIDEBAR_W + 16,
            top: HEADER_H + 38,
            right: w - 16,
            bottom: h - 56 - if self.multiple_pages() { 36 } else { 0 },
        };
        let pv_brush = CreateSolidBrush(self.theme.surface);
        let pv_pen = CreatePen(PS_SOLID, 1, self.theme.border);
        let ob = SelectObject(mem_dc, pv_brush);
        let op = SelectObject(mem_dc, pv_pen);
        let _ = RoundRect(
            mem_dc,
            pv_rect.left,
            pv_rect.top,
            pv_rect.right,
            pv_rect.bottom,
            UiConfig::CORNER_RADIUS * 2,
            UiConfig::CORNER_RADIUS * 2,
        );
        SelectObject(mem_dc, op);
        SelectObject(mem_dc, ob);
        let _ = DeleteObject(pv_brush);
        let _ = DeleteObject(pv_pen);

        if let Some(pv) = &self.preview {
            let avail_w = (pv_rect.right - pv_rect.left - 24).max(1);
            let avail_h = (pv_rect.bottom - pv_rect.top - 24).max(1);
            let scale = (avail_w as f64 / pv.w.max(1) as f64)
                .min(avail_h as f64 / pv.h.max(1) as f64)
                .min(1.0);
            let dw = ((pv.w as f64 * scale).round() as i32).max(1);
            let dh = ((pv.h as f64 * scale).round() as i32).max(1);
            let dx = pv_rect.left + (pv_rect.right - pv_rect.left - dw) / 2;
            let dy = pv_rect.top + (pv_rect.bottom - pv_rect.top - dh) / 2;
            let _ = SetStretchBltMode(mem_dc, HALFTONE);
            let _ = StretchBlt(mem_dc, dx, dy, dw, dh, pv.dc, 0, 0, pv.w, pv.h, SRCCOPY);
        } else {
            let old_f = SelectObject(mem_dc, self.font_regular);
            let _ = SetTextColor(mem_dc, self.theme.text_secondary);
            let mut empty_r = pv_rect;
            let msg_str = match self.tab {
                CollectionTab::History => "No captures in history yet.",
                CollectionTab::Batch => "Active batch is empty. Press Win+Shift+A to append.",
            };
            let mut empty_t: Vec<u16> = msg_str.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut empty_t,
                &mut empty_r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(mem_dc, old_f);
        }

        if !self.status_msg.is_empty() {
            let old_f = SelectObject(mem_dc, self.font_regular);
            let _ = SetTextColor(mem_dc, self.theme.text_secondary);
            let mut sr = RECT {
                left: SIDEBAR_W + 16,
                top: h - 44,
                right: w - 360,
                bottom: h - 14,
            };
            let mut st: Vec<u16> = self.status_msg.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut st,
                &mut sr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(mem_dc, old_f);
        }

        // Draw buttons
        let old_f = SelectObject(mem_dc, self.font_regular);
        for btn in &self.buttons {
            let hovered = self.hover_btn == Some(btn.id);
            let fill = if btn.active || hovered {
                self.theme.accent
            } else {
                self.theme.surface_alt
            };
            let border = if btn.active {
                self.theme.accent_border
            } else {
                self.theme.border
            };
            let b_brush = CreateSolidBrush(fill);
            let b_pen = CreatePen(PS_SOLID, if btn.active { 2 } else { 1 }, border);
            let ob = SelectObject(mem_dc, b_brush);
            let op = SelectObject(mem_dc, b_pen);
            let _ = RoundRect(
                mem_dc,
                btn.rect.left,
                btn.rect.top,
                btn.rect.right,
                btn.rect.bottom,
                UiConfig::BUTTON_RADIUS * 2,
                UiConfig::BUTTON_RADIUS * 2,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(b_brush);
            let _ = DeleteObject(b_pen);

            let _ = SetTextColor(
                mem_dc,
                if btn.active || hovered {
                    COLORREF(0x00FFFFFF)
                } else {
                    self.theme.text_primary
                },
            );
            let mut r = btn.rect;
            let mut wide: Vec<u16> = btn.label.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        SelectObject(mem_dc, old_f);

        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(mem_bmp);
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }

    unsafe fn paint_history_cards(&self, mem_dc: HDC, view_h: i32) {
        let items_snapshot: Vec<_> = self.collection.borrow().items().to_vec();
        for (idx, item) in items_snapshot.iter().enumerate() {
            let Some((_, rect, chk_rect)) = self.card_rects.get(idx).copied() else {
                continue;
            };
            if rect.bottom < HEADER_H || rect.top > view_h {
                continue;
            }

            let is_sel = self.selected_id == Some(item.id);
            let is_checked = self.checked_history_ids.contains(&item.id);
            let card_fill = if is_sel {
                self.theme.surface_alt
            } else {
                self.theme.bg
            };
            let border_col = if is_sel {
                self.theme.accent_border
            } else {
                self.theme.border
            };

            let c_brush = CreateSolidBrush(card_fill);
            let c_pen = CreatePen(PS_SOLID, if is_sel { 2 } else { 1 }, border_col);
            let ob = SelectObject(mem_dc, c_brush);
            let op = SelectObject(mem_dc, c_pen);
            let _ = RoundRect(
                mem_dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                UiConfig::BUTTON_RADIUS * 2,
                UiConfig::BUTTON_RADIUS * 2,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(c_brush);
            let _ = DeleteObject(c_pen);

            // Manual selection checkbox
            let chk_fill = if is_checked {
                self.theme.accent
            } else {
                self.theme.surface
            };
            let cb = CreateSolidBrush(chk_fill);
            let cp = CreatePen(PS_SOLID, 1, self.theme.border);
            let ob2 = SelectObject(mem_dc, cb);
            let op2 = SelectObject(mem_dc, cp);
            let _ = RoundRect(
                mem_dc,
                chk_rect.left,
                chk_rect.top,
                chk_rect.right,
                chk_rect.bottom,
                4,
                4,
            );
            SelectObject(mem_dc, op2);
            SelectObject(mem_dc, ob2);
            let _ = DeleteObject(cb);
            let _ = DeleteObject(cp);

            if is_checked {
                let old_f = SelectObject(mem_dc, self.font_bold);
                let _ = SetTextColor(mem_dc, COLORREF(0x00FFFFFF));
                let mut cr = chk_rect;
                let mut mark: Vec<u16> = "✓".encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut mark,
                    &mut cr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(mem_dc, old_f);
            }

            let tx = rect.left + 32;
            let ty = rect.top + 8;
            let tw = 74;
            let th = CARD_H - 16;
            let mut col_mut = self.collection.borrow_mut();
            if let Some(thumb) = col_mut.get_or_load_thumbnail(item.id) {
                if let Some((tdc, tbmp)) = create_dib_dc(thumb) {
                    let scale = (tw as f64 / thumb.width.max(1) as f64)
                        .min(th as f64 / thumb.height.max(1) as f64)
                        .min(1.0);
                    let dw = ((thumb.width as f64 * scale).round() as i32).max(1);
                    let dh = ((thumb.height as f64 * scale).round() as i32).max(1);
                    let dx = tx + (tw - dw) / 2;
                    let dy = ty + (th - dh) / 2;
                    let _ = SetStretchBltMode(mem_dc, HALFTONE);
                    let _ = StretchBlt(
                        mem_dc,
                        dx,
                        dy,
                        dw,
                        dh,
                        tdc,
                        0,
                        0,
                        thumb.width as i32,
                        thumb.height as i32,
                        SRCCOPY,
                    );
                    let _ = DeleteObject(tbmp);
                    let _ = DeleteDC(tdc);
                }
            }
            drop(col_mut);

            let old_font = SelectObject(mem_dc, self.font_bold);
            let _ = SetTextColor(mem_dc, self.theme.text_primary);
            let mut r_dim = RECT {
                left: tx + tw + 8,
                top: rect.top + 10,
                right: rect.right - 8,
                bottom: rect.top + 30,
            };
            let mut t_dim: Vec<u16> = format!("#{}  {}×{}", item.id, item.width, item.height)
                .encode_utf16()
                .collect();
            let _ = DrawTextW(
                mem_dc,
                &mut t_dim,
                &mut r_dim,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            SelectObject(mem_dc, self.font_regular);
            let _ = SetTextColor(mem_dc, self.theme.text_secondary);
            let mut r_time = RECT {
                left: tx + tw + 8,
                top: rect.top + 32,
                right: rect.right - 8,
                bottom: rect.top + 50,
            };
            let mut t_time: Vec<u16> = item.timestamp_label.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut t_time,
                &mut r_time,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            if let Some(orig) = item.duplicate_of {
                let _ = SetTextColor(mem_dc, self.theme.warning);
                let mut r_dup = RECT {
                    left: tx + tw + 8,
                    top: rect.top + 50,
                    right: rect.right - 8,
                    bottom: rect.top + 68,
                };
                let mut t_dup: Vec<u16> =
                    format!("Duplicate of #{}", orig).encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t_dup,
                    &mut r_dup,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            SelectObject(mem_dc, old_font);
        }
    }

    unsafe fn paint_batch_cards(&self, mem_dc: HDC, view_h: i32) {
        let items: Vec<_> = self.batch.borrow().items().to_vec();
        for (idx, item) in items.iter().enumerate() {
            let Some((_, rect, _)) = self.card_rects.get(idx).copied() else {
                continue;
            };
            if rect.bottom < HEADER_H || rect.top > view_h {
                continue;
            }

            let c_brush = CreateSolidBrush(self.theme.bg);
            let c_pen = CreatePen(PS_SOLID, 1, self.theme.border);
            let ob = SelectObject(mem_dc, c_brush);
            let op = SelectObject(mem_dc, c_pen);
            let _ = RoundRect(
                mem_dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                UiConfig::BUTTON_RADIUS * 2,
                UiConfig::BUTTON_RADIUS * 2,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(c_brush);
            let _ = DeleteObject(c_pen);

            let old_font = SelectObject(mem_dc, self.font_bold);
            let _ = SetTextColor(mem_dc, self.theme.text_primary);
            let mut r1 = RECT {
                left: rect.left + 12,
                top: rect.top + 14,
                right: rect.right - 10,
                bottom: rect.top + 36,
            };
            let mut t1: Vec<u16> = format!("Batch #{}  •  {}×{}", item.id, item.width, item.height)
                .encode_utf16()
                .collect();
            let _ = DrawTextW(
                mem_dc,
                &mut t1,
                &mut r1,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            SelectObject(mem_dc, self.font_regular);
            let _ = SetTextColor(mem_dc, self.theme.text_secondary);
            let mut r2 = RECT {
                left: rect.left + 12,
                top: rect.top + 38,
                right: rect.right - 10,
                bottom: rect.top + 58,
            };
            let mut t2: Vec<u16> = format!("Captured at {}", item.timestamp_label)
                .encode_utf16()
                .collect();
            let _ = DrawTextW(
                mem_dc,
                &mut t2,
                &mut r2,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(mem_dc, old_font);
        }
    }
}

impl Drop for CollectionWindowState {
    fn drop(&mut self) {
        crate::compose::worker::invalidate_history();
        unsafe {
            let _ = DeleteObject(self.font_bold);
            let _ = DeleteObject(self.font_regular);
        }
    }
}

fn create_dib_dc(img: &CapturedImage) -> Option<(HDC, HBITMAP)> {
    unsafe {
        let screen_dc = GetDC(HWND::default());
        let dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: img.width as i32,
                biHeight: -(img.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default()],
        };
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let res = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0);
        ReleaseDC(HWND::default(), screen_dc);
        if let Ok(bmp) = res {
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(img.bgra.as_ptr(), ptr as *mut u8, img.bgra.len());
                SelectObject(dc, bmp);
                return Some((dc, bmp));
            }
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(dc);
        None
    }
}

#[derive(Default)]
pub struct CollectionWindowManager {
    hwnd: Option<HWND>,
}

impl CollectionWindowManager {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_or_focus(
        &mut self,
        owner_hwnd: HWND,
        collection: Rc<RefCell<SessionCollection>>,
        batch: Rc<RefCell<BatchStore>>,
        composition: Rc<RefCell<Option<CompositionResult>>>,
        layout: BatchLayout,
        batch_limit: usize,
        tab: CollectionTab,
        theme: Theme,
        select_id: Option<u64>,
    ) {
        if let Some(hwnd) = self.hwnd {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CollectionWindowState;
                    if !ptr.is_null() {
                        let st = &mut *ptr;
                        st.theme = theme;
                        apply_native_window_theme(hwnd, &theme, true);
                        st.layout = layout;
                        st.batch_limit = batch_limit;
                        st.tab = tab;
                        if let Some(id) = select_id {
                            st.selected_id = Some(id);
                        }
                        st.preview = None;
                        st.ensure_valid_selection();
                        st.rebuild_layout();
                        st.load_selected_preview();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                    return;
                }
            }
        }

        let class_name = to_wide_null("EzSnipCollectionWindowClass");
        let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(collection_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };

        unsafe {
            RegisterClassExW(&wc);
            let state = Box::new(CollectionWindowState::new(
                owner_hwnd,
                collection,
                batch,
                composition,
                layout,
                batch_limit,
                tab,
                theme,
                select_id,
            ));
            let state_ptr = Box::into_raw(state);
            let title = to_wide_null("EzSnip — Collection & Batch Studio");

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                140,
                100,
                1000,
                660,
                None,
                None,
                hinstance,
                Some(state_ptr as *const c_void),
            ) else {
                drop(Box::from_raw(state_ptr));
                return;
            };

            apply_native_window_theme(hwnd, &theme, true);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            self.hwnd = Some(hwnd);
        }
    }

    pub fn refresh_if_open(&self, theme: Theme, layout: BatchLayout, batch_limit: usize) {
        if let Some(hwnd) = self.hwnd {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CollectionWindowState;
                    if !ptr.is_null() {
                        let st = &mut *ptr;
                        st.theme = theme;
                        apply_native_window_theme(hwnd, &theme, true);
                        st.layout = layout;
                        st.batch_limit = batch_limit;
                        st.preview = None;
                        st.ensure_valid_selection();
                        st.clamp_scroll();
                        st.rebuild_layout();
                        st.load_selected_preview();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
        }
    }

    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

impl Drop for CollectionWindowManager {
    fn drop(&mut self) {
        self.close();
    }
}

unsafe extern "system" fn collection_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let st = &mut *(cs.lpCreateParams as *mut CollectionWindowState);
        st.client_w = r.right - r.left;
        st.client_h = r.bottom - r.top;
        st.rebuild_layout();
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CollectionWindowState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(ptr));
        return LRESULT(0);
    }

    let state = &mut *ptr;

    match msg {
        WM_HISTORY_READY => {
            if let Some(job) = state.history_job.take() {
                match job.rx.try_recv() {
                    Err(_) => state.history_job = Some(job),
                    Ok(Err(e)) => state.status_msg = e,
                    Ok(Ok(c))
                        if state.tab == CollectionTab::History
                            && job.ids == state.checked_history_ids
                            && job.layout == state.layout =>
                    {
                        state.history_pages = Some((job.ids, job.layout, c, 0));
                        state.output_page(hwnd, job.save);
                    }
                    _ => state.status_msg.clear(),
                }
                state.rebuild_layout();
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            state.client_w = (lparam.0 & 0xFFFF) as i16 as i32;
            state.client_h = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.clamp_scroll();
            state.rebuild_layout();
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.scroll_y -= delta / 3;
            state.clamp_scroll();
            state.rebuild_layout();
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let hit = state
                .buttons
                .iter()
                .find(|b| {
                    pt.x >= b.rect.left
                        && pt.x < b.rect.right
                        && pt.y >= b.rect.top
                        && pt.y < b.rect.bottom
                })
                .map(|b| b.id);
            if hit != state.hover_btn {
                state.hover_btn = hit;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cursor_id = if state.hover_btn.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(c) = LoadCursorW(None, cursor_id) {
                SetCursor(c);
            }
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            if let Some(btn_id) = state
                .buttons
                .iter()
                .find(|b| {
                    pt.x >= b.rect.left
                        && pt.x < b.rect.right
                        && pt.y >= b.rect.top
                        && pt.y < b.rect.bottom
                })
                .map(|b| b.id)
            {
                state.handle_button(hwnd, btn_id);
                return LRESULT(0);
            }

            if pt.y >= HEADER_H && state.tab == CollectionTab::History {
                if let Some((id, _, chk_rect)) =
                    state.card_rects.iter().copied().find(|(_, r, _)| {
                        pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
                    })
                {
                    if pt.x >= chk_rect.left
                        && pt.x < chk_rect.right
                        && pt.y >= chk_rect.top
                        && pt.y < chk_rect.bottom
                    {
                        state.history_pages = None;
                        state.history_job = None;
                        crate::compose::worker::invalidate_history();
                        if let Some(pos) = state.checked_history_ids.iter().position(|&x| x == id) {
                            state.checked_history_ids.remove(pos);
                        } else {
                            state.checked_history_ids.push(id);
                        }
                        state.rebuild_layout();
                    } else {
                        state.selected_id = Some(id);
                        state.load_selected_preview();
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DELETE, VK_ESCAPE};
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let _ = DestroyWindow(hwnd);
            } else if vk == VK_DELETE.0 && state.tab == CollectionTab::History {
                state.handle_button(hwnd, BTN_DELETE);
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
pub(crate) fn post_batch_action(owner: HWND, action: usize) {
    crate::logger::log_info("collection", &format!("posting batch action {action}"));
    let result = unsafe { PostMessageW(owner, WM_BATCH_UI_ACTION, WPARAM(action), LPARAM(0)) };
    crate::logger::log_info(
        "collection",
        &format!("batch action {action} post: {result:?}"),
    );
}

#[test]
fn save_all_uses_ordered_png_names_and_never_overwrites() {
    let root = std::env::temp_dir().join(format!(
        "ezsnip-pages-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("Batch.png");
    let pages = vec![vec![1, 2], vec![3, 4]];
    save_pages(&path, &pages).unwrap();
    assert!(save_pages(&path, &[vec![0]]).is_err());
    for (i, data) in pages.iter().enumerate() {
        assert_eq!(
            &std::fs::read(root.join(format!("Batch_pages/page_{:03}.png", i + 1))).unwrap(),
            data
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
