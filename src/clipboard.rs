use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;

use crate::capture::CapturedImage;

/// Builds a bottom-up `CF_DIB` payload (`BITMAPINFOHEADER` + 32-bit BGRA rows).
/// Bottom-up DIBs (`biHeight > 0`) are universally supported by all Windows applications.
pub fn build_cf_dib_bytes(image: &CapturedImage) -> Vec<u8> {
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_bytes = (image.width as usize) * 4;
    let pixel_bytes = row_bytes * (image.height as usize);
    let mut buf = vec![0u8; header_size + pixel_bytes];

    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: image.width as i32,
        biHeight: image.height as i32, // Positive = bottom-up DIB
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: pixel_bytes as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    unsafe {
        std::ptr::copy_nonoverlapping(
            &header as *const BITMAPINFOHEADER as *const u8,
            buf.as_mut_ptr(),
            header_size,
        );
    }

    // Copy top-down image rows into bottom-up DIB order.
    let height = image.height as usize;
    for dst_row in 0..height {
        let src_row = height - 1 - dst_row;
        let src_start = src_row * row_bytes;
        let dst_start = header_size + dst_row * row_bytes;
        buf[dst_start..dst_start + row_bytes]
            .copy_from_slice(&image.bgra[src_start..src_start + row_bytes]);
    }

    buf
}

/// Copies a captured image to the Windows clipboard as `CF_DIB`.
pub fn copy_image_to_clipboard(image: &CapturedImage) -> Result<(), String> {
    copy_checked(image, HWND::default(), None)
}
pub fn copy_checked(
    image: &CapturedImage,
    owner: HWND,
    expected: Option<u32>,
) -> Result<(), String> {
    if image.width == 0 || image.height == 0 {
        return Err("Cannot copy empty image to clipboard".to_string());
    }

    let dib_bytes = build_cf_dib_bytes(image);

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, dib_bytes.len())
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("GlobalLock failed".to_string());
        }

        std::ptr::copy_nonoverlapping(dib_bytes.as_ptr(), ptr as *mut u8, dib_bytes.len());
        let _ = GlobalUnlock(hmem);

        if OpenClipboard(owner).is_err() {
            let _ = GlobalFree(hmem);
            return Err("OpenClipboard failed".to_string());
        }

        let res = (|| -> Result<(), String> {
            if expected.is_some_and(|seq| {
                seq != windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
            }) {
                return Err("Clipboard changed".into());
            }
            EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
            SetClipboardData(CF_DIB.0 as u32, HANDLE(hmem.0))
                .map_err(|e| format!("SetClipboardData failed: {e}"))?;
            Ok(())
        })();

        let _ = CloseClipboard();

        if res.is_err() {
            // Only free if SetClipboardData did not take ownership.
            let _ = GlobalFree(HGLOBAL(hmem.0));
        }

        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_payload_is_bottom_up_with_valid_header() {
        let img = CapturedImage {
            width: 2,
            height: 2,
            bgra: vec![
                1, 2, 3, 255, 4, 5, 6, 255, // top row (row 0)
                7, 8, 9, 255, 10, 11, 12, 255, // bottom row (row 1)
            ],
        };
        let bytes = build_cf_dib_bytes(&img);
        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        assert_eq!(bytes.len(), header_size + 16);

        let header = unsafe { &*(bytes.as_ptr() as *const BITMAPINFOHEADER) };
        assert_eq!(header.biWidth, 2);
        assert_eq!(header.biHeight, 2);
        assert_eq!(header.biBitCount, 32);
        assert_eq!(header.biSizeImage, 16);

        // First row in bottom-up DIB must be the bottom row of the top-down image.
        assert_eq!(
            &bytes[header_size..header_size + 8],
            &[7, 8, 9, 255, 10, 11, 12, 255]
        );
        assert_eq!(
            &bytes[header_size + 8..header_size + 16],
            &[1, 2, 3, 255, 4, 5, 6, 255]
        );
    }
}
