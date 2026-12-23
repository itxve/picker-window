use picker_window::{WindowCapture, pick_window};
use std::fs;

fn main() -> anyhow::Result<()> {
    println!("正在调起窗口选择器...");
    let Some(win) = pick_window() else {
        println!("已取消选择");
        return Ok(());
    };

    fs::create_dir_all("frames")?;

    WindowCapture::new(win).with_fps(6).run(|idx, frame| {
        println!("收到第 {} 帧: {}x{}", idx, frame.width(), frame.height());
        let _ = frame.save(format!("frames/frame_{}.png", idx));
        idx < 10
    })?;

    println!("测试完成！");
    Ok(())
}
