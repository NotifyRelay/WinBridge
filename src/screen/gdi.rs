//! GDI 屏幕抓取。
//!
//! 抓取全屏并缩放到 160×90 的内存位图，按直方图取主色。

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SelectObject, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

use super::ScreenColor;

/// 采样宽度。
const CAPTURE_WIDTH: i32 = 160;

/// 采样高度。
const CAPTURE_HEIGHT: i32 = 90;

/// 直方图桶数。
const BINS: usize = 8;

/// 每桶覆盖的取值范围。
const VALUES_PER_BIN: usize = 32;

/// 抓取屏幕主色。
pub fn capture_color() -> Option<ScreenColor> {
    // SAFETY: 取屏幕 DC 与创建内存 DC 都是 Win32 调用，无外部内存借用。
    unsafe {
        let screen_dc = GetDC(HWND(std::ptr::null_mut()));
        if screen_dc.0.is_null() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.0.is_null() {
            let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);
            return None;
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, CAPTURE_WIDTH, CAPTURE_HEIGHT);
        if bitmap.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(mem_dc.0));
            let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);
            return None;
        }
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));

        let screen_width = GetSystemMetrics(SM_CXSCREEN);
        let screen_height = GetSystemMetrics(SM_CYSCREEN);
        let stretched =
            StretchBlt(
                mem_dc,
                0,
                0,
                CAPTURE_WIDTH,
                CAPTURE_HEIGHT,
                screen_dc,
                0,
                0,
                screen_width,
                screen_height,
                SRCCOPY,
            );
        let mut pixels = vec![0u8; (CAPTURE_WIDTH * CAPTURE_HEIGHT * 4) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: CAPTURE_WIDTH,
                biHeight: -CAPTURE_HEIGHT,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default(); 1],
        };
        let read =
            GetDIBits(
                screen_dc,
                bitmap,
                0,
                CAPTURE_HEIGHT as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info as *mut _,
                DIB_RGB_COLORS,
            );

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteObject(HGDIOBJ(mem_dc.0));
        let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);

        if !stretched.as_bool() || read == 0 {
            return None;
        }
        predominant_color(&pixels)
    }
}

/// 高亮桶占比阈值：累计到该比例的桶即停止收集。
const TOP_THRESHOLD: f64 = 0.3;

/// 高亮桶与加权平均的混合比例：高亮桶占主导。
const TOP_WEIGHT: f64 = 0.6;

/// 桶序偏移：高亮桶的权重按桶序加一点偏移，避免边界偏暗。
const BIN_DISPLACEMENT: f64 = 0.01;

/// 直方图主色。
///
/// 各通道按 8 桶统计，取加权平均与高亮桶的混合值：加权平均反映整体色调，
/// 高亮桶取明暗两端的显著颜色。口径与 Windows 归档端一致。
pub fn predominant_color(pixels: &[u8]) -> Option<ScreenColor> {
    let count = pixels.len() / 4;
    if count == 0 {
        return None;
    }
    let mut hist_b = [0u32; BINS];
    let mut hist_g = [0u32; BINS];
    let mut hist_r = [0u32; BINS];
    for chunk in pixels.as_chunks::<4>().0 {
        hist_b[(chunk[0] as usize / VALUES_PER_BIN).min(BINS - 1)] += 1;
        hist_g[(chunk[1] as usize / VALUES_PER_BIN).min(BINS - 1)] += 1;
        hist_r[(chunk[2] as usize / VALUES_PER_BIN).min(BINS - 1)] += 1;
    }

    let average = |hist: &[u32; BINS]| -> f64 {
        let mut sum = 0f64;
        for (bin, value) in hist.iter().enumerate() {
            let weight = bin as f64 / count as f64;
            sum += *value as f64 * weight;
        }
        sum * VALUES_PER_BIN as f64
    };

    // 高亮桶：从最亮的桶往下收集，累计占比达阈值即止。
    let top = |hist: &[u32; BINS]| -> f64 {
        let mut sum = 0f64;
        let mut taken = 0u32;
        for bin in (0..BINS).rev() {
            if (taken as f64) / (count as f64) < TOP_THRESHOLD {
                sum += hist[bin] as f64 * (bin as f64 + BIN_DISPLACEMENT);
                taken += hist[bin];
            }
        }
        if taken > 0 {
            sum / taken as f64 * VALUES_PER_BIN as f64
        } else {
            0.0
        }
    };

    let mix = |hist: &[u32; BINS]| -> u8 {
        let value = TOP_WEIGHT * top(hist) + (1.0 - TOP_WEIGHT) * average(hist);
        value.round().clamp(0.0, 255.0) as u8
    };

    Some(ScreenColor {
        r: mix(&hist_r),
        g: mix(&hist_g),
        b: mix(&hist_b),
    })
}
