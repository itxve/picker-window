use anyhow::{Context, Result};
use image::{RgbImage, RgbaImage};
use std::ops::ControlFlow;
use std::time::{Duration, Instant};
use xcap::Window as XWindow;

pub trait Capture {
    fn grab(&mut self) -> Result<RgbImage>;
}

fn rgba_to_rgb(rgba: &RgbaImage) -> RgbImage {
    let (w, h) = rgba.dimensions();
    let raw = rgba.as_raw();
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for chunk in raw.chunks_exact(4) {
        rgb.extend_from_slice(&chunk[..3]);
    }
    RgbImage::from_raw(w, h, rgb).expect("buffer size mismatch")
}

pub struct WindowCapture {
    win: XWindow,
    fps: u32,
}

impl WindowCapture {
    pub fn new(win: XWindow, fps: u32) -> Result<Self> {
        anyhow::ensure!(
            !win.is_minimized().unwrap_or(false),
            "目标窗口已最小化，请还原窗口后重试"
        );
        Ok(Self { win, fps })
    }

    pub fn window(&self) -> &XWindow {
        &self.win
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps;
    }

    pub fn warmup(&mut self) -> Result<()> {
        let _ = self.win.capture_image()?;
        Ok(())
    }

    pub fn describe(&self) -> String {
        format!(
            "{} \"{}\" {}x{} @ {}fps",
            self.win.app_name().unwrap_or_default(),
            self.win.title().unwrap_or_default(),
            self.win.width().unwrap_or(0),
            self.win.height().unwrap_or(0),
            self.fps
        )
    }

    /// 内部按 self.fps 驱动抓帧循环，回调返回 ControlFlow::Break(()) 时停止
    pub fn run<F>(&mut self, mut on_frame: F) -> Result<()>
    where
        F: FnMut(RgbImage) -> Result<ControlFlow<()>>,
    {
        loop {
            let tick = Instant::now();
            let img = self.grab()?;

            if let ControlFlow::Break(()) = on_frame(img)? {
                break;
            }

            if self.fps > 0 {
                let interval = Duration::from_secs_f64(1.0 / self.fps as f64);
                if let Some(remain) = interval.checked_sub(tick.elapsed()) {
                    std::thread::sleep(remain);
                }
            }
        }
        Ok(())
    }
}

impl Capture for WindowCapture {
    fn grab(&mut self) -> Result<RgbImage> {
        let rgba = self
            .win
            .capture_image()
            .context("窗口抓帧失败（窗口可能已关闭或最小化）")?;
        Ok(rgba_to_rgb(&rgba))
    }
}
