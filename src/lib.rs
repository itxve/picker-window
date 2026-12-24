#[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
mod macos;

#[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
mod fallback;

use anyhow::Result;
use image::RgbImage;

pub trait Capture {
    fn grab(&self) -> Result<RgbImage>;
}

/// 跨平台选中的窗口句柄
pub struct SelectedWindow {
    #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
    pub(crate) inner: objc2::rc::Retained<objc2_screen_capture_kit::SCContentFilter>,

    #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
    pub(crate) inner: xcap::Window,
}

impl Capture for SelectedWindow {
    /// 单帧抓取：macOS 原生路径复用一次性 SCStream（每次启停流，平时零资源占用）；
    /// fallback 路径直接走 xcap 单次 capture_image。
    fn grab(&self) -> Result<RgbImage> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        {
            macos::ncapture::WindowCapture::new(self.inner.clone()).grab()
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            let rgba = self.inner.capture_image()?;
            Ok(image::DynamicImage::ImageRgba8(rgba).into_rgb8())
        }
    }
}

/// 调起窗口选择器（macOS 默认原生选择器；Windows 或开启 macos-xcap 时走 fallback）
pub fn pick_window() -> Option<SelectedWindow> {
    #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
    {
        macos::npick::pick_content_filter().map(|filter| SelectedWindow { inner: filter })
    }

    #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
    {
        fallback::picker::WindowPicker::new()
            .ok()?
            .pick()
            .ok()?
            .map(|win| SelectedWindow { inner: win })
    }
}

/// 跨平台窗口循环捕获器
pub struct WindowCapture {
    target: SelectedWindow,
    fps: u32,
}

impl WindowCapture {
    pub fn new(target: SelectedWindow) -> Self {
        Self { target, fps: 30 }
    }

    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps.max(1);
        self
    }

    /// 按设定的 FPS 循环捕获画面，统一回调输出 RgbImage，返回 false 时停止
    pub fn run<F>(self, mut on_frame: F) -> Result<()>
    where
        F: FnMut(usize, RgbImage) -> bool + Send + 'static,
    {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        {
            macos::ncapture::WindowCapture::new(self.target.inner)
                .with_fps(self.fps)
                .run(move |idx, rgba| {
                    // 将 macOS 的 RgbaImage 转为与 fallback 一致的 RgbImage
                    let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
                    on_frame(idx, rgb)
                })
                .map_err(|e| anyhow::anyhow!("{}", e))
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            use std::ops::ControlFlow;
            let mut cap = fallback::capture::WindowCapture::new(self.target.inner, self.fps)?;
            cap.warmup()?;

            let mut idx = 0;
            cap.run(move |rgb| {
                idx += 1;
                if on_frame(idx, rgb) {
                    Ok(ControlFlow::Continue(()))
                } else {
                    Ok(ControlFlow::Break(()))
                }
            })
        }
    }
}
