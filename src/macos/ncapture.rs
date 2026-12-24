use anyhow::Result;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use block2::RcBlock;
use image::{RgbImage, RgbaImage};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput,
    SCStreamOutputType,
};

use crate::Capture;

pub type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
type FrameCallback = Box<dyn FnMut(usize, RgbaImage) -> bool + Send + 'static>;

struct StreamHandlerIvars {
    frame_count: AtomicUsize,
    stopped: Arc<AtomicBool>,
    callback: Mutex<FrameCallback>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SCStreamLoopHandler"]
    #[ivars = StreamHandlerIvars]
    struct StreamHandler;

    unsafe impl NSObjectProtocol for StreamHandler {}

    unsafe impl SCStreamDelegate for StreamHandler {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop_with_error(&self, _stream: &SCStream, error: &NSError) {
            eprintln!("捕获流已停止或出错: {:?}", error);
            self.ivars().stopped.store(true, Ordering::SeqCst);
        }
    }

    unsafe impl SCStreamOutput for StreamHandler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output_sample_buffer(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            of_type: SCStreamOutputType,
        ) {
            if of_type != SCStreamOutputType::Screen || self.ivars().stopped.load(Ordering::SeqCst)
            {
                return;
            }

            unsafe {
                let Some(image_buffer) = sample_buffer.image_buffer() else {
                    return;
                };
                CVPixelBufferLockBaseAddress(&image_buffer, CVPixelBufferLockFlags::ReadOnly);

                let width = CVPixelBufferGetWidth(&image_buffer);
                let height = CVPixelBufferGetHeight(&image_buffer);
                let bytes_per_row = CVPixelBufferGetBytesPerRow(&image_buffer);
                let base_addr = CVPixelBufferGetBaseAddress(&image_buffer) as *const u8;

                if !base_addr.is_null() && width > 0 && height > 0 {
                    // 按行拷贝并把 BGRA 转为标准 RGBA（自动跳过每行末尾的内存对齐 padding）
                    let mut rgba_buf = vec![0u8; width * height * 4];
                    for y in 0..height {
                        let src_row =
                            std::slice::from_raw_parts(base_addr.add(y * bytes_per_row), width * 4);
                        let dst_row = &mut rgba_buf[y * width * 4..(y + 1) * width * 4];
                        for x in 0..width {
                            let i = x * 4;
                            dst_row[i] = src_row[i + 2]; // R
                            dst_row[i + 1] = src_row[i + 1]; // G
                            dst_row[i + 2] = src_row[i]; // B
                            dst_row[i + 3] = src_row[i + 3]; // A
                        }
                    }

                    if let Some(img) = RgbaImage::from_raw(width as u32, height as u32, rgba_buf) {
                        let idx = self.ivars().frame_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if let Ok(mut cb) = self.ivars().callback.lock() {
                            if !cb(idx, img) {
                                self.ivars().stopped.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }

                CVPixelBufferUnlockBaseAddress(&image_buffer, CVPixelBufferLockFlags::ReadOnly);
            }
        }
    }
);

impl StreamHandler {
    fn new(stopped: Arc<AtomicBool>, callback: FrameCallback) -> Retained<Self> {
        let this = Self::alloc().set_ivars(StreamHandlerIvars {
            frame_count: AtomicUsize::new(0),
            stopped,
            callback: Mutex::new(callback),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct WindowCapture {
    filter: Retained<SCContentFilter>,
    fps: u32,
}

impl WindowCapture {
    pub fn new(filter: Retained<SCContentFilter>) -> Self {
        Self { filter, fps: 30 }
    }

    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps.max(1);
        self
    }

    /// 按设定的 FPS 持续循环捕获
    pub fn run<F>(&self, on_frame: F) -> AppResult<()>
    where
        F: FnMut(usize, RgbaImage) -> bool + Send + 'static,
    {
        self.start_stream(self.fps, on_frame)
    }

    /// 内部私有方法：统一管理 SCStream 的创建、运行与回收
    fn start_stream<F>(&self, fps: u32, on_frame: F) -> AppResult<()>
    where
        F: FnMut(usize, RgbaImage) -> bool + Send + 'static,
    {
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            let rect = self.filter.contentRect();
            let scale = self.filter.pointPixelScale() as f64;
            if rect.size.width > 0.0 && rect.size.height > 0.0 {
                config.setWidth((rect.size.width * scale) as usize);
                config.setHeight((rect.size.height * scale) as usize);
            }
            config.setMinimumFrameInterval(CMTime {
                value: 1,
                timescale: fps.max(1) as i32,
                flags: CMTimeFlags(1),
                epoch: 0,
            });
            config.setPixelFormat(0x42475241); // 'BGRA'
            config.setQueueDepth(3);
        }

        let stopped = Arc::new(AtomicBool::new(false));
        let handler = StreamHandler::new(stopped.clone(), Box::new(on_frame));

        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &self.filter,
                &config,
                Some(ProtocolObject::from_ref(&*handler)),
            )
        };

        unsafe {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*handler),
                    SCStreamOutputType::Screen,
                    None,
                )
                .map_err(|e| format!("挂载视频流输出失败: {:?}", e))?;

            let start_block = RcBlock::new(|error: *mut NSError| {
                if !error.is_null() {
                    eprintln!("启动捕获流失败: {:?}", unsafe { &*error });
                }
            });
            stream.startCaptureWithCompletionHandler(Some(&start_block));
        }

        while !stopped.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
        }

        unsafe {
            let stop_block = RcBlock::new(|_error: *mut NSError| {});
            stream.stopCaptureWithCompletionHandler(Some(&stop_block));
        }
        std::thread::sleep(Duration::from_millis(50));

        Ok(())
    }
}

impl crate::Capture for WindowCapture {
    /// 单独抓取一帧（按需启停，抓完立即释放系统流，平时零资源占用）
    fn grab(&self) -> Result<RgbImage> {
        let (tx, rx) = mpsc::sync_channel::<RgbImage>(1);
        let tx = Mutex::new(Some(tx));
        self.start_stream(60, move |_idx, rgba| {
            let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
            if let Some(sender) = tx.lock().unwrap().take() {
                let _ = sender.send(rgb);
            }
            false
        })
        .map_err(|e| anyhow::anyhow!("{}", e))?;
        rx.recv().map_err(|_| anyhow::anyhow!("未能获取到单帧截图"))
    }
}
