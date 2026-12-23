//! 冻结屏幕 → 悬浮高亮窗口（其余压暗 0.7）→ 点击返回 xcap::Window
//!
//! 对外只有 WindowPicker：new() 冻结+枚举，pick() 返回被选中的 xcap::Window。
//! macOS / Windows 通用；平台差异全部收在 cfg 里，调用方无感。

use image::RgbaImage;
use minifb::{Key, MouseButton, Scale, Window, WindowOptions};
use mouse_position::mouse_position::Mouse;
use xcap::{Monitor, Window as XWindow};

// ─────────────────────────── 几何 / 工具 ───────────────────────────

#[derive(Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

fn rect_of(w: &XWindow) -> Rect {
    Rect {
        x: w.x().unwrap_or(0),
        y: w.y().unwrap_or(0),
        w: w.width().unwrap_or(0) as i32,
        h: w.height().unwrap_or(0) as i32,
    }
}

fn inside(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// Window::all() 按 z 从顶到底排好，第一个命中即最上层
fn hit(wins: &[XWindow], x: i32, y: i32) -> Option<&XWindow> {
    wins.iter().find(|w| inside(rect_of(w), x, y))
}

/// 全局鼠标坐标，与 kCGWindowBounds / GetWindowInfo 客户区坐标同系
fn global_mouse() -> Option<(i32, i32)> {
    match Mouse::get_mouse_position() {
        Mouse::Position { x, y } => Some((x, y)),
        Mouse::Error => None,
    }
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn to_buffer(img: &RgbaImage) -> Vec<u32> {
    img.as_raw()
        .chunks_exact(4)
        .map(|c| rgb(c[0], c[1], c[2]))
        .collect()
}

/// 非选中区域叠 70% 黑（原色 * 0.3），只算一次
fn dim_base(base: &[u32]) -> Vec<u32> {
    base.iter()
        .map(|&p| {
            let r = ((p >> 16) & 0xff) * 3 / 10;
            let g = ((p >> 8) & 0xff) * 3 / 10;
            let b = (p & 0xff) * 3 / 10;
            (r << 16) | (g << 8) | b
        })
        .collect()
}

// ─────────────────────── 窗口过滤（平台相关） ───────────────────────

/// macOS 专属：xcap 未按 kCGWindowLayer==0 过滤，Dock(20)/菜单栏(24) 等
/// 覆盖整屏且排最前，必须按 app_name 黑名单 + 几何规则剔除。
#[cfg(target_os = "macos")]
fn is_system_ui(app: &str) -> bool {
    matches!(
        app,
        "Dock"
            | "程序坞"
            | "Window Server"
            | "WindowServer"
            | "窗口服务器"
            | "SystemUIServer"
            | "ControlCenter"
            | "控制中心"
            | "NotificationCenter"
            | "Notification Centre"
            | "通知中心"
            | "Menu Bar"
            | "菜单栏"
            | "Spotlight"
            | "聚焦"
            | "Screenshot"
            | "截屏"
            | "Wallpaper"
            | "壁纸"
    )
}

#[cfg(target_os = "macos")]
fn is_pickable(w: &XWindow, sw: i32, sh: i32) -> bool {
    let r = rect_of(w);
    if r.w < 40 || r.h < 40 {
        return false;
    }
    if is_system_ui(&w.app_name().unwrap_or_default()) {
        return false;
    }
    if r.w >= sw * 95 / 100 && r.h < 150 {
        return false;
    }
    if r.w >= sw * 95 / 100 && r.h >= sh * 95 / 100 && w.title().unwrap_or_default().is_empty() {
        return false;
    }
    true
}

/// Windows 上 xcap 的 ImplWindow::all() 已过滤 tool windows / 不可见 /
/// cloaked / 同进程 / 空矩形 / Program Manager，只需尺寸下限。
#[cfg(not(target_os = "macos"))]
fn is_pickable(w: &XWindow, _sw: i32, _sh: i32) -> bool {
    let r = rect_of(w);
    r.w >= 40 && r.h >= 40
}

// ─────────────────────────── 绘制 ───────────────────────────

/// 把命中的窗口矩形从 dim 还原成清晰原图（按行 copy，无逐像素混合）
fn restore_region(
    buf: &mut [u32],
    base: &[u32],
    bw: usize,
    bh: usize,
    r: Rect,
    ox: i32,
    oy: i32,
    sx: f32,
    sy: f32,
) {
    let x0 = (((r.x - ox) as f32 * sx).max(0.0) as usize).min(bw);
    let y0 = (((r.y - oy) as f32 * sy).max(0.0) as usize).min(bh);
    let x1 = (((r.x - ox + r.w) as f32 * sx).max(0.0) as usize).min(bw);
    let y1 = (((r.y - oy + r.h) as f32 * sy).max(0.0) as usize).min(bh);
    for y in y0..y1 {
        let (a, b) = (y * bw + x0, y * bw + x1);
        if a < b {
            buf[a..b].copy_from_slice(&base[a..b]);
        }
    }
}

/// 3 点宽蓝框；sx/sy 是 buffer 像素 / 坐标单位（macOS≈2，Windows=1）
fn draw_border(buf: &mut [u32], bw: usize, bh: usize, r: Rect, ox: i32, oy: i32, sx: f32, sy: f32) {
    let x0 = (((r.x - ox) as f32 * sx).max(0.0)) as usize;
    let y0 = (((r.y - oy) as f32 * sy).max(0.0)) as usize;
    let x1 = (((r.x - ox + r.w) as f32 * sx) as usize).min(bw);
    let y1 = (((r.y - oy + r.h) as f32 * sy) as usize).min(bh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let blue = rgb(0, 0x62, 0xff);
    let t = (3.0 * sx).round().max(1.0) as usize;
    for y in y0..y1 {
        for d in 0..t {
            buf[y * bw + (x0 + d).min(x1 - 1)] = blue;
            buf[y * bw + (x1 - 1 - d).max(x0)] = blue;
        }
    }
    for x in x0..x1 {
        for d in 0..t {
            buf[(y0 + d).min(y1 - 1) * bw + x] = blue;
            buf[(y1 - 1 - d).max(y0) * bw + x] = blue;
        }
    }
}

// ─────────────────────────── 对外 API ───────────────────────────

/// 一次冻结 + 一次窗口枚举，之后所有 hit / 画框 / 交付复用同一份数据
pub struct WindowPicker {
    wins: Vec<XWindow>,
    base: Vec<u32>,
    dim: Vec<u32>,
    bw: usize,
    bh: usize, // buffer 尺寸（物理像素）
    w: usize,
    h: usize, // 窗口尺寸
    ox: i32,
    oy: i32, // 屏幕原点
    sx: f32,
    sy: f32, // buffer 像素 / 坐标单位
}

impl WindowPicker {
    /// 冻结第一帧 + 建窗口索引；平台 DPI 初始化在内部自动完成
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        // Windows：必须在创建任何 HWND 之前声明 PerMonitorV2，否则
        // GetWindowRect 给逻辑坐标、DWM 帧界与 GetCursorPos 给物理坐标，坐标会混
        #[cfg(target_os = "windows")]
        {
            use std::sync::Once;
            use windows::Win32::UI::HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
            };
            static INIT: Once = Once::new();
            INIT.call_once(|| unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            });
        }

        let mons = Monitor::all()?;
        let idx = mons
            .iter()
            .position(|m| m.is_primary().unwrap_or(false))
            .unwrap_or(0);
        let mon = mons[idx].clone();
        let (ox, oy) = (mon.x().unwrap_or(0), mon.y().unwrap_or(0));

        #[cfg(target_os = "macos")]
        let scale: f32 = mon.scale_factor().map(|s| s as f32).unwrap_or(1.0);

        // 冻结帧保持原始物理像素，绝不 resize（否则 Retina 一缩一放会糊）
        let shot = mon.capture_image()?;
        let (bw, bh) = (shot.width() as usize, shot.height() as usize);
        // macOS：窗口用点尺寸、buffer 2x 物理像素；Windows：两者都用物理像素
        #[cfg(target_os = "macos")]
        let (win_w, win_h) = (
            (bw as f32 / scale).round().max(1.0) as usize,
            (bh as f32 / scale).round().max(1.0) as usize,
        );
        #[cfg(not(target_os = "macos"))]
        let (win_w, win_h) = (bw, bh);
        let (sx, sy) = (bw as f32 / win_w as f32, bh as f32 / win_h as f32);
        let (sw, sh) = (win_w as i32, win_h as i32);

        let base = to_buffer(&shot);
        let dim = dim_base(&base);

        let wins: Vec<XWindow> = XWindow::all()?
            .into_iter()
            .filter(|w| !w.is_minimized().unwrap_or(true))
            .filter(|w| is_pickable(w, sw, sh))
            .collect();

        Ok(Self {
            wins,
            base,
            dim,
            bw,
            bh,
            w: win_w,
            h: win_h,
            ox,
            oy,
            sx,
            sy,
        })
    }

    pub fn len(&self) -> usize {
        self.wins.len()
    }

    /// 列出候选窗口，直接给 xcap::Window 引用
    pub fn windows(&self) -> impl Iterator<Item = &XWindow> + '_ {
        self.wins.iter()
    }

    /// 坐标 → xcap::Window（不弹 UI，可单独用于全局热键路径）
    pub fn window_at(&self, x: i32, y: i32) -> Option<XWindow> {
        hit(&self.wins, x, y).cloned()
    }

    /// 开 overlay，悬浮高亮，点击后返回被选中的 xcap::Window；Esc / 关窗为 None
    pub fn pick(&self) -> Result<Option<XWindow>, Box<dyn std::error::Error>> {
        Ok(self.pick_with_point()?.map(|(_, _, w)| w))
    }

    /// 同上，但额外带回点击坐标 (x, y, window)
    pub fn pick_with_point(
        &self,
    ) -> Result<Option<(i32, i32, XWindow)>, Box<dyn std::error::Error>> {
        let mut win = Window::new(
            "选窗",
            self.w,
            self.h,
            WindowOptions {
                borderless: true,
                title: false,
                resize: false,
                topmost: true,
                scale: Scale::X1,
                ..WindowOptions::default()
            },
        )
        .map_err(|e| format!("打开选窗窗口失败: {e}"))?;
        win.set_position(self.ox as isize, self.oy as isize);
        win.set_target_fps(30);

        let mut buf = self.base.clone();
        let mut prev_down = false;
        let mut point: Option<(i32, i32)> = None;

        while win.is_open() && !win.is_key_down(Key::Escape) {
            let (gx, gy) = global_mouse().unwrap_or((0, 0));
            buf.copy_from_slice(&self.dim);
            if let Some(hovered) = hit(&self.wins, gx, gy) {
                let r = rect_of(hovered);
                restore_region(
                    &mut buf, &self.base, self.bw, self.bh, r, self.ox, self.oy, self.sx, self.sy,
                );
                draw_border(
                    &mut buf, self.bw, self.bh, r, self.ox, self.oy, self.sx, self.sy,
                );
            }
            win.update_with_buffer(&buf, self.bw, self.bh)
                .map_err(|e| format!("刷新缓冲失败: {e}"))?;

            let down = win.get_mouse_down(MouseButton::Left);
            if down && !prev_down {
                point = Some((gx, gy));
                break;
            }
            prev_down = down;
        }
        drop(win);
        #[cfg(target_os = "macos")]
        {
            // 让 Cocoa RunLoop 处理 NSWindow 的 orderOut / close 销毁事件，避免遮罩残留卡死屏幕
            if let Ok(mut dummy) = Window::new(
                "",
                1,
                1,
                WindowOptions {
                    borderless: true,
                    title: false,
                    ..WindowOptions::default()
                },
            ) {
                dummy.update();
            }
        }
        Ok(match point {
            None => None,
            Some((x, y)) => self.window_at(x, y).map(|w| (x, y, w)),
        })
    }
}
