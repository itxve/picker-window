use eframe::egui;
use picker_window::{Capture, SelectedWindow, pick_window_nonblocking};
use std::{fs, sync::mpsc::Receiver};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([460.0, 260.0]),
        ..Default::default()
    };

    eframe::run_native(
        "picker-window GUI 示例",
        options,
        Box::new(|cc| {
            // 简单配置中文字体回退（macOS 苹方 / Windows 微软雅黑）
            setup_cjk_font(&cc.egui_ctx);
            Ok(Box::new(DemoApp::default()))
        }),
    )
}

#[derive(Default)]
struct DemoApp {
    /// 正在等待系统选窗器返回结果的通道
    pick_rx: Option<Receiver<Option<SelectedWindow>>>,
    /// 当前已连接的窗口句柄
    selected_window: Option<SelectedWindow>,
    /// 状态提示文案
    status: String,
}

impl eframe::App for DemoApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. 每帧轮询非阻塞选窗结果（不卡住 UI 渲染）
        if let Some(rx) = &self.pick_rx {
            match rx.try_recv() {
                Ok(Some(win)) => {
                    self.pick_rx = None;
                    let title = win.title();
                    let app = win.app_name();
                    let w = win.width().unwrap_or(0);
                    let h = win.height().unwrap_or(0);
                    let id = win.id().unwrap_or(0);
                    self.status =
                        format!("已连接: [{}] {} ({}x{}, WindowID={})", app, title, w, h, id);
                    self.selected_window = Some(win);
                }
                Ok(None) => {
                    self.pick_rx = None;
                    self.status = "用户取消了窗口选择".to_string();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    // 仍在等待用户点选，请求下一帧继续轮询
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.pick_rx = None;
                    self.status = "选窗通道意外断开".to_string();
                }
            }
        }

        // 2. 绘制界面控件
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("picker-window 非阻塞选窗演示");
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                let is_picking = self.pick_rx.is_some();
                let btn_text = if self.selected_window.is_some() {
                    "重新选择窗口"
                } else {
                    "连接窗口"
                };

                // 点击按钮时直接在 UI 主线程调起非阻塞选窗器
                if ui
                    .add_enabled(!is_picking, egui::Button::new(btn_text))
                    .clicked()
                {
                    match pick_window_nonblocking() {
                        Ok(rx) => {
                            self.pick_rx = Some(rx);
                            self.status = "请在系统选择器中点选目标窗口...".to_string();
                        }
                        Err(e) => {
                            self.status = format!("调起选窗器失败: {e}");
                        }
                    }
                }

                if is_picking {
                    ui.spinner();
                    ui.label("等待选择中...");
                }

                // 断开连接按钮
                if self.selected_window.is_some()
                    && ui
                        .add_enabled(!is_picking, egui::Button::new("断开连接"))
                        .clicked()
                {
                    self.selected_window = None;
                    self.status = "已断开窗口连接".to_string();
                }
            });

            ui.add_space(12.0);

            // 已连接窗口后的操作区
            if let Some(win) = &mut self.selected_window {
                ui.group(|ui| {
                    ui.label(format!(
                        "窗口坐标: ({}, {})  |  尺寸: {}x{}",
                        win.x().unwrap_or(0),
                        win.y().unwrap_or(0),
                        win.width().unwrap_or(0),
                        win.height().unwrap_or(0)
                    ));

                    ui.add_space(6.0);
                    if ui.button("📸 截取当前窗口一帧 (gui_shot.png)").clicked() {
                        match win.grab() {
                            Ok(img) => {
                                std::fs::create_dir_all("frames").unwrap();
                                if let Err(e) = img.save("frames/gui_shot.png") {
                                    self.status = format!("保存图片失败: {e}");
                                } else {
                                    self.status = format!(
                                        "截图已保存至 frames/gui_shot.png ({}x{})",
                                        img.width(),
                                        img.height()
                                    );
                                }
                            }
                            Err(e) => {
                                self.status = format!("截图失败: {e}");
                            }
                        }
                    }
                });
            }

            ui.add_space(12.0);
            if !self.status.is_empty() {
                ui.label(&self.status);
            }
        });
    }
}

/// 加载系统常见中文字体避免界面乱码
fn setup_cjk_font(ctx: &egui::Context) {
    let candidates = [
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "C:\\Windows\\Fonts\\msyh.ttc",
    ];
    for path in candidates {
        if let Ok(data) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".to_owned(), egui::FontData::from_owned(data).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            ctx.set_fonts(fonts);
            break;
        }
    }
}
