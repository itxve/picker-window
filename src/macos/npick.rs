use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventSubtype,
    NSEventType,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSPoint};
use objc2_screen_capture_kit::{
    SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration,
    SCContentSharingPickerMode, SCContentSharingPickerObserver, SCStream,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

// =========================================================================
// GUI（egui / eframe / winit）专用：非阻塞选窗（不调用 app.run()）
// =========================================================================
struct AsyncPickerObserverIvars {
    tx: RefCell<Option<Sender<Option<crate::SelectedWindow>>>>,
    self_keep_alive: RefCell<Option<Retained<AsyncPickerObserver>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "EguiNativePickerObserver"]
    #[ivars = AsyncPickerObserverIvars]
    struct AsyncPickerObserver;

    unsafe impl NSObjectProtocol for AsyncPickerObserver {}

    unsafe impl SCContentSharingPickerObserver for AsyncPickerObserver {
        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn did_update_filter(
            &self,
            picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            _stream: Option<&SCStream>,
        ) {
            unsafe {
                picker.setActive(false);
                picker.removeObserver(ProtocolObject::from_ref(self));
            }
            if let Some(tx) = self.ivars().tx.borrow_mut().take() {
                let _ = tx.send(Some(crate::SelectedWindow {
                    inner: filter.retain(),
                }));
            }
            *self.ivars().self_keep_alive.borrow_mut() = None;
        }

        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn did_cancel(&self, picker: &SCContentSharingPicker, _stream: Option<&SCStream>) {
            unsafe {
                picker.setActive(false);
                picker.removeObserver(ProtocolObject::from_ref(self));
            }
            if let Some(tx) = self.ivars().tx.borrow_mut().take() {
                let _ = tx.send(None);
            }
            *self.ivars().self_keep_alive.borrow_mut() = None;
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn did_fail(&self, error: &NSError) {
            eprintln!("系统选窗器启动失败: {:?}", error);
            unsafe {
                let picker = SCContentSharingPicker::sharedPicker();
                picker.setActive(false);
                picker.removeObserver(ProtocolObject::from_ref(self));
            }
            if let Some(tx) = self.ivars().tx.borrow_mut().take() {
                let _ = tx.send(None);
            }
            *self.ivars().self_keep_alive.borrow_mut() = None;
        }
    }
);

impl AsyncPickerObserver {
    fn new(mtm: MainThreadMarker, tx: Sender<Option<crate::SelectedWindow>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AsyncPickerObserverIvars {
            tx: RefCell::new(Some(tx)),
            self_keep_alive: RefCell::new(None),
        });
        let retained: Retained<Self> = unsafe { msg_send![super(this), init] };
        *retained.ivars().self_keep_alive.borrow_mut() = Some(retained.clone());
        retained
    }
}

pub fn pick_content_filter_nonblocking(
    tx: Sender<Option<crate::SelectedWindow>>,
) -> Result<(), &'static str> {
    let mtm = MainThreadMarker::new().ok_or("pick_window_nonblocking 必须在 UI 主线程调用")?;
    let _observer = AsyncPickerObserver::new(mtm, tx);

    unsafe {
        let picker = SCContentSharingPicker::sharedPicker();
        let config = SCContentSharingPickerConfiguration::new();
        config.setAllowedPickerModes(SCContentSharingPickerMode::SingleWindow);

        picker.setDefaultConfiguration(&config);
        picker.addObserver(ProtocolObject::from_ref(&*_observer));
        picker.setActive(true);
        picker.present();
    }

    Ok(())
}

struct PickerObserverIvars {
    selected_filter: Rc<RefCell<Option<Retained<SCContentFilter>>>>,
    mtm: MainThreadMarker,
}

/// 停止 NSApplication 事件循环，并发送一个空事件立即将其唤醒退出
fn stop_app_loop(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.stop(None);

    unsafe {
        if let Some(dummy_event) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0, // 直接传 i16 类型的 0
            0,
            0,
        ) {
            app.postEvent_atStart(&dummy_event, true);
        }
    }
}
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NativeStreamPickerObserver"]
    #[ivars = PickerObserverIvars]
    struct PickerObserver;

    unsafe impl NSObjectProtocol for PickerObserver {}

    unsafe impl SCContentSharingPickerObserver for PickerObserver {
        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn did_update_filter(
            &self,
            picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            _stream: Option<&SCStream>,
        ) {
            println!("已收到系统选窗回调，正在关闭选择器...");
            unsafe {
                picker.setActive(false);
                // 使用 objc2 安全的 retain 方法持有 SCContentFilter
                let retained = filter.retain();
                *self.ivars().selected_filter.borrow_mut() = Some(retained);
            }
            stop_app_loop(self.ivars().mtm);
        }

        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn did_cancel(&self, picker: &SCContentSharingPicker, _stream: Option<&SCStream>) {
            println!("用户取消了选择");
            unsafe {
                picker.setActive(false);
            }
            stop_app_loop(self.ivars().mtm);
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn did_fail(&self, error: &NSError) {
            eprintln!("系统选窗器启动失败: {:?}", error);
            stop_app_loop(self.ivars().mtm);
        }
    }
);

impl PickerObserver {
    fn new(
        mtm: MainThreadMarker,
        selected_filter: Rc<RefCell<Option<Retained<SCContentFilter>>>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PickerObserverIvars {
            selected_filter,
            mtm,
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// 弹出 macOS 原生窗口选择器，返回选中的 SCContentFilter
pub fn pick_content_filter() -> Option<Retained<SCContentFilter>> {
    let mtm = MainThreadMarker::new().expect("必须在主线程调用");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    let selected_filter = Rc::new(RefCell::new(None));
    let observer = PickerObserver::new(mtm, selected_filter.clone());

    unsafe {
        let picker = SCContentSharingPicker::sharedPicker();
        let config = SCContentSharingPickerConfiguration::new();
        config.setAllowedPickerModes(SCContentSharingPickerMode::SingleWindow);

        picker.setDefaultConfiguration(&config);
        picker.addObserver(ProtocolObject::from_ref(&*observer));
        picker.setActive(true);
        picker.present();

        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        app.run();

        picker.removeObserver(ProtocolObject::from_ref(&*observer));
    }

    selected_filter.borrow_mut().take()
}
