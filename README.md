# picker-window

[![Crates.io](https://shields.io)](https://crates.io)
[![Documentation](https://docs.rs)](https://docs.rs)

跨平台 Rust 窗口选择与帧捕获库。

- **macOS 默认模式（零手写画框）**：调用系统原生 `SCContentSharingPicker`（macOS 14.0+）缩略图选窗；支持通过 `Capture` trait 按需单张抓拍，或通过 `SCStream` 硬件管线按指定 FPS 持续推流输出 `RgbImage`（基于 `objc2-screen-capture-kit`，零 Swift 编译器桥接，兼容 macOS 15.x SDK）。
- **Windows / 跨平台通用模式（`xcap` + `minifb` 冻结遮罩）**：当运行在 Windows（或 macOS 开启 `macos-xcap` feature）时，自动切换为「冻结主屏 → 悬浮高亮最上层窗口 → 点击选窗 → `xcap` 抓帧」的纯 Rust 实现。

---

## 架构与平台后端

| 运行环境 / 特性配置                     | 选窗方式                                     | 捕获管线                                 | 返回类型          |
| :-------------------------------------- | :------------------------------------------- | :--------------------------------------- | :---------------- |
| **macOS（默认）**                       | 系统原生 `SCContentSharingPicker` 缩略图弹窗 | `ScreenCaptureKit` (`SCStream`) 硬件回调 | `image::RgbImage` |
| **macOS (`features = ["macos-xcap"]`)** | `minifb` 无边框冻结遮罩 + 蓝框高亮           | `xcap::Window::capture_image()`          | `image::RgbImage` |
| **Windows（默认）**                     | `minifb` 无边框冻结遮罩 + 蓝框高亮           | `xcap::Window::capture_image()`          | `image::RgbImage` |

---

## 安装

### 使用 `cargo add`（推荐）

```bash
# 默认配置：macOS 走原生 ScreenCaptureKit，Windows 走 xcap + minifb
cargo add picker-window

# 可选：强制让 macOS 也使用 xcap + minifb 冻结屏幕选窗方案
cargo add picker-window --features macos-xcap
```

### 或手动添加到 `Cargo.toml`

```toml
[dependencies]
picker-window = "0.1.1"

# 可选：macOS 强制使用 xcap 方案
# picker-window = { version = "0.1.1", features = ["macos-xcap"] }
```

---

## 快速开始

### 1. 选窗后按需单张截图（`Capture` trait）

库对外暴露统一的 `Capture` trait，`SelectedWindow` 和 `WindowCapture` 均已实现该 trait，拿到窗口后可在任意位置随时调用 `.grab()` 抓拍一帧（返回 `image::RgbImage`）：

```rust
use picker_window::{pick_window, Capture, WindowCapture};

fn main() -> anyhow::Result<()> {
    // 1. 调起窗口选择器（返回 None 表示用户取消）
    let Some(mut win) = pick_window() else {
        println!("已取消选择");
        return Ok(());
    };

    // 2. 直接在 SelectedWindow 上按需单独抓一帧
    let img = win.grab()?;
    img.save("snapshot.png")?;

    // 3. 包装为 WindowCapture 后同样支持单帧 .grab()
    let mut capturer = WindowCapture::new(win).with_fps(6);
    let img2 = capturer.grab()?;
    img2.save("snapshot_2.png")?;

    Ok(())
}
```

### 2. 固定帧率持续循环捕获

```rust
use std::fs;
use picker_window::{pick_window, WindowCapture};

fn main() -> anyhow::Result<()> {
    let Some(win) = pick_window() else {
        return Ok(());
    };

    fs::create_dir_all("frames")?;

    // 按 6 FPS 循环捕获画面，回调返回 false 时停止
    WindowCapture::new(win)
        .with_fps(6)
        .run(|idx, frame| {
            println!("收到第 {} 帧: {}x{}", idx, frame.width(), frame.height());
            let _ = frame.save(format!("frames/frame_{}.png", idx));
            idx < 50
        })?;

    Ok(())
}
```

---

## 本地运行与测试

```bash
# macOS 默认原生 ScreenCaptureKit 模式
cargo run --example demo

# 强制测试 xcap + minifb 冻结遮罩模式
cargo run --example demo --features macos-xcap
```

> **macOS 权限提示**：首次运行前，请在 **系统设置 → 隐私与安全性 → 录屏与系统录音** 中勾选你的终端（Terminal / iTerm2 / VS Code）或编译产物，否则无法列出或捕获其他应用窗口画面。

---

## Fallback 后端原理与坐标细节（`xcap` + `minifb`）

在 Windows 或启用 `macos-xcap` 时，库内部采用线性无 `unsafe` 的冻结选窗流程：

1. **冻结屏幕**：通过 `Monitor::all()` 获取主屏原点 `(ox, oy)` 与 `scale_factor()`，截取第一帧并按点尺寸缩放后贴入置顶无边框 `minifb::Window`。
2. **全局坐标命中**：通过 `mouse_position` 读取全局左上原点坐标，与 `xcap::Window` 的 `x()/y()/width()/height()` 直接比对，避免窗口内局部坐标偏移和 Y 轴翻转问题。
3. **系统 UI 窗口过滤（`is_pickable`）**：在 macOS 下 `CGWindowListCopyWindowInfo` 会返回 `layer != 0` 的全屏系统层（如 Dock / 程序坞、菜单栏、控制中心），内部通过以下规则自动过滤，防止鼠标永远命中桌面或 Dock：
   - 排除系统 UI 进程黑名单（Dock / 程序坞、Window Server、控制中心、通知中心、Spotlight 等）
   - 排除横贯整屏的系统细条（`w >= 95% 屏宽 && h < 150`）
   - 排除覆盖整屏且无标题的系统叠层（保留有标题的全屏正常应用）
   - 过滤宽高小于 `40×40` 的微小组件窗口

---

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
