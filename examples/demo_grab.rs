use picker_window::{Capture, WindowCapture, pick_window};
use std::{fs, thread, time::Duration};

fn main() -> anyhow::Result<()> {
    println!("正在调起窗口选择器...");
    let Some(win) = pick_window() else {
        println!("已取消选择");
        return Ok(());
    };

    fs::create_dir_all("frames")?;

    let frame = win.grab()?;
    frame.save("frames/frame.png")?;

    thread::sleep(Duration::from_secs(5));

    let frame = win.grab()?;
    frame.save("frames/frame2.png")?;
    println!("测试完成！");
    Ok(())
}
