#[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
mod macos;

#[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
mod fallback;

use anyhow::Result;
use image::RgbaImage;
use std::sync::mpsc::{self, Receiver};

pub trait Capture {
    fn grab(&self) -> Result<RgbaImage>;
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
    fn grab(&self) -> Result<RgbaImage> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        {
            macos::ncapture::WindowCapture::new(self.inner.clone()).grab()
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            let rgba = self.inner.capture_image()?;
            Ok(rgba)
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

/// 【GUI 应用专用】非阻塞弹出窗口选择器，通过 Receiver 接收结果
/// - macOS（默认原生模式）：必须在 UI 主线程（如 egui 的 update 中）调用，不会阻塞 UI 渲染
/// - Windows / macOS-xcap 模式：自动在后台线程弹出冻结遮罩，不卡住主界面
/// 内部用于跨线程传递 SCContentFilter 的 Send 包装器
#[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
pub(crate) struct SendFilter(
    pub(crate) objc2::rc::Retained<objc2_screen_capture_kit::SCContentFilter>,
);

#[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
unsafe impl Send for SendFilter {}

// 必须加上这两行，允许 SelectedWindow 跨线程通过 mpsc 通道传递给后台 worker 线程
unsafe impl Send for SelectedWindow {}
unsafe impl Sync for SelectedWindow {}

pub fn pick_window_nonblocking() -> Result<Receiver<Option<SelectedWindow>>> {
    let (tx, rx) = mpsc::channel();

    #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
    {
        // 直接把外部的 tx 传给 npick 回调包装
        macos::npick::pick_content_filter_nonblocking(tx).map_err(|e| anyhow::anyhow!("{}", e))?;
    }

    #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
    {
        std::thread::spawn(move || {
            let res = fallback::picker::WindowPicker::new()
                .ok()
                .and_then(|p| p.pick().ok())
                .flatten()
                .map(|win| SelectedWindow { inner: win });
            let _ = tx.send(res);
        });
    }

    Ok(rx)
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
        F: FnMut(usize, RgbaImage) -> bool + Send + 'static,
    {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        {
            macos::ncapture::WindowCapture::new(self.target.inner)
                .with_fps(self.fps)
                .run(move |idx, rgba| {
                    // 将 macOS 的 RgbaImage 转为与 fallback 一致的 RgbImage
                    on_frame(idx, rgba)
                })
                .map_err(|e| anyhow::anyhow!("{}", e))
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            use std::ops::ControlFlow;
            let mut cap = fallback::capture::WindowCapture::new(self.target.inner, self.fps)?;
            cap.warmup()?;

            let mut idx = 0;
            cap.run(move |rgba| {
                idx += 1;
                if on_frame(idx, rgba) {
                    Ok(ControlFlow::Continue(()))
                } else {
                    Ok(ControlFlow::Break(()))
                }
            })
        }
    }
}

impl SelectedWindow {
    /// 获取窗口唯一 ID（对应 macOS 的 CGWindowID / Windows 的 HWND 数值）
    pub fn id(&self) -> Option<u32> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            self.inner
                .includedWindows()
                .iter()
                .next()
                .map(|w| w.windowID())
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            self.inner.id().ok()
        }
    }

    /// 获取窗口标题
    pub fn title(&self) -> String {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            self.inner
                .includedWindows()
                .iter()
                .next()
                .and_then(|w| w.title())
                .map(|s| s.to_string())
                .unwrap_or_default()
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            self.inner.title().unwrap_or_default()
        }
    }

    /// 获取所属应用名称
    pub fn app_name(&self) -> String {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            self.inner
                .includedWindows()
                .iter()
                .next()
                .and_then(|w| w.owningApplication())
                .map(|app| app.applicationName().to_string())
                .unwrap_or_default()
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            self.inner.app_name().unwrap_or_default()
        }
    }

    /// 获取窗口逻辑宽度与高度 `(width, height)`
    pub fn size(&self) -> (u32, u32) {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            let rect = self.inner.contentRect();
            (
                rect.size.width.max(0.0) as u32,
                rect.size.height.max(0.0) as u32,
            )
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            (
                self.inner.width().unwrap_or(0),
                self.inner.height().unwrap_or(0),
            )
        }
    }

    /// 获取窗口左上角全局 X 坐标
    pub fn x(&self) -> Result<i32> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            let win = self
                .inner
                .includedWindows()
                .iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("未找到对应的 SCWindow"))?;
            Ok(win.frame().origin.x as i32)
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            Ok(self.inner.x()?)
        }
    }

    /// 获取窗口左上角全局 Y 坐标
    pub fn y(&self) -> Result<i32> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            let win = self
                .inner
                .includedWindows()
                .iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("未找到对应的 SCWindow"))?;
            Ok(win.frame().origin.y as i32)
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            Ok(self.inner.y()?)
        }
    }

    /// 获取窗口逻辑宽度
    pub fn width(&self) -> Result<u32> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            let rect = self.inner.contentRect();
            if rect.size.width > 0.0 {
                return Ok(rect.size.width as u32);
            }
            let win = self
                .inner
                .includedWindows()
                .iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("未找到对应的 SCWindow"))?;
            Ok(win.frame().size.width.max(0.0) as u32)
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            Ok(self.inner.width()?)
        }
    }

    /// 获取窗口逻辑高度
    pub fn height(&self) -> Result<u32> {
        #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
        unsafe {
            let rect = self.inner.contentRect();
            if rect.size.height > 0.0 {
                return Ok(rect.size.height as u32);
            }
            let win = self
                .inner
                .includedWindows()
                .iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("未找到对应的 SCWindow"))?;
            Ok(win.frame().size.height.max(0.0) as u32)
        }

        #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
        {
            Ok(self.inner.height()?)
        }
    }

    /// 可选：直接暴露底层原生句柄（按平台条件编译）
    #[cfg(all(target_os = "macos", not(feature = "macos-xcap")))]
    pub fn as_sc_filter(&self) -> &objc2_screen_capture_kit::SCContentFilter {
        &self.inner
    }

    #[cfg(any(not(target_os = "macos"), feature = "macos-xcap"))]
    pub fn as_xcap_window(&self) -> &xcap::Window {
        &self.inner
    }
}
