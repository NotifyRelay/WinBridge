//! 屏幕取色。
//!
//! 经 GDI 抓取屏幕缩略图，取直方图加权主色。
//! 采样与加权口径与 Windows 归档端一致：160×90 采样，8 桶直方图，桶序加权。

#[cfg(target_os = "windows")]
mod gdi;

/// 一个屏幕颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenColor {
    /// 红。
    pub r: u8,
    /// 绿。
    pub g: u8,
    /// 蓝。
    pub b: u8,
}

/// 抓取屏幕主色。
///
/// 抓取失败时返回 None。
#[cfg(target_os = "windows")]
pub fn capture_color() -> Option<ScreenColor> {
    gdi::capture_color()
}

/// 非 Windows 平台无屏幕取色。
#[cfg(not(target_os = "windows"))]
pub fn capture_color() -> Option<ScreenColor> {
    None
}

/// 屏幕帧。
///
/// 像素按 BGRA 排列；提供按位置与按区域取色。
#[cfg(target_os = "windows")]
pub use gdi::Frame;

/// 屏幕帧。
///
/// 非 Windows 平台无屏幕帧。
#[cfg(not(target_os = "windows"))]
pub struct Frame;

/// 抓取屏幕帧。
///
/// 抓取失败时返回 None。
#[cfg(target_os = "windows")]
pub fn capture_frame() -> Option<Frame> {
    gdi::capture_frame()
}

/// 非 Windows 平台无屏幕帧。
#[cfg(not(target_os = "windows"))]
pub fn capture_frame() -> Option<Frame> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 像素缓冲的主色计算：纯红缓冲的主色为红。
    ///
    /// 高亮桶按桶序还原取值，故纯红的红通道取最高桶的桶序值而非满值，
    /// 与 Windows 归档端的口径一致。
    #[test]
    fn predominant_color_of_a_red_buffer_is_red() {
        let mut pixels = vec![0u8; 4 * 16];
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk[0] = 0;
            chunk[1] = 0;
            chunk[2] = 255;
            chunk[3] = 255;
        }
        let color = gdi::predominant_color(&pixels).expect("主色可算");
        assert_eq!(color.r, 224, "红通道取最高桶的桶序值");
        assert_eq!(color.g, 0, "绿通道应为零");
        assert_eq!(color.b, 0, "蓝通道应为零");
    }

    /// 空缓冲没有主色。
    #[test]
    fn an_empty_buffer_has_no_color() {
        assert!(gdi::predominant_color(&[]).is_none());
    }
}
