use crate::{backend::Result, commands::Desktop};
use std::{
    path::Path,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

static QUIT_APPROVED: AtomicBool = AtomicBool::new(false);

pub fn approve_quit() {
    QUIT_APPROVED.store(true, Ordering::SeqCst);
}

pub struct NativeDesktop;

impl Desktop for NativeDesktop {
    fn copy_text(&self, text: &str) -> Result<()> {
        copy_text(text)
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        reveal(path)
    }

    fn open(&self, path: &Path) -> Result<()> {
        open(path)
    }
}

pub struct MenuActions {
    pub show: Rc<dyn Fn()>,
    pub hide: Rc<dyn Fn()>,
    pub is_visible: Rc<dyn Fn() -> bool>,
    pub settings: Rc<dyn Fn()>,
    pub quit: Rc<dyn Fn()>,
}

pub struct Notifications;

#[cfg(target_os = "macos")]
mod imp {
    use super::{MenuActions, Notifications, QUIT_APPROVED};
    use crate::{
        backend::Result,
        icons,
        notify::{self, Notifier},
        tray,
        types::{AppError, Note, PanelState},
    };
    use block2::RcBlock;
    use objc2::{
        AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool, Imp, ProtocolObject, Sel},
        sel,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationTerminateReply, NSCellImagePosition, NSEventMask,
        NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem, NSPanel, NSPasteboard,
        NSPasteboardTypeString, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSWindow,
        NSWindowDidDeminiaturizeNotification, NSWindowDidMiniaturizeNotification, NSWorkspace,
    };
    use objc2_foundation::{
        NSArray, NSBundle, NSData, NSError, NSNotification, NSNotificationCenter, NSObject,
        NSObjectProtocol, NSSize, NSString, NSURL,
    };
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
        UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use std::{
        cell::RefCell,
        path::Path,
        rc::Rc,
        sync::{
            Arc, Mutex, OnceLock,
            atomic::{AtomicU64, Ordering},
        },
        time::{SystemTime, UNIX_EPOCH},
    };

    pub fn copy_text(text: &str) -> Result<()> {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        // SAFETY: NSPasteboardTypeString is a standard AppKit constant.
        let kind = unsafe { NSPasteboardTypeString };
        if pb.setString_forType(&NSString::from_str(text), kind) {
            Ok(())
        } else {
            Err(AppError {
                kind: "app".into(),
                message: "The clipboard refused the text.".into(),
            })
        }
    }

    pub fn reveal(path: &Path) -> Result<()> {
        let file_url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let urls = NSArray::from_retained_slice(&[file_url]);
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
        Ok(())
    }

    pub fn open(path: &Path) -> Result<()> {
        let file_url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        if NSWorkspace::sharedWorkspace().openURL(&file_url) {
            Ok(())
        } else {
            Err(AppError {
                kind: "app".into(),
                message: format!("macOS could not open {}.", path.display()),
            })
        }
    }

    pub fn activate_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            if app.respondsToSelector(sel!(activate)) {
                app.activate();
            } else {
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
            }
        }
    }

    fn is_regular_window(window: &NSWindow) -> bool {
        !window.isKindOfClass(NSPanel::class())
    }

    fn notification_is_panel(notification: &NSNotification) -> bool {
        notification
            .object()
            .is_some_and(|obj| is_panel_object(&obj))
    }

    fn is_panel_object(obj: &AnyObject) -> bool {
        let mut cls = Some(obj.class());
        let panel_cls = NSPanel::class();
        while let Some(current) = cls {
            if current == panel_cls {
                return true;
            }
            cls = current.superclass();
        }
        false
    }

    pub fn window_is_miniaturized() -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let app = NSApplication::sharedApplication(mtm);
        app.windows()
            .iter()
            .any(|window| is_regular_window(&window) && window.isMiniaturized())
    }

    struct VisibilityObserverIvars {
        on_change: Rc<dyn Fn(bool)>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = VisibilityObserverIvars]
        struct WindowVisibilityObserver;

        impl WindowVisibilityObserver {
            #[unsafe(method(onMiniaturize:))]
            fn on_miniaturize(&self, notification: &NSNotification) {
                if notification_is_panel(notification) {
                    return;
                }
                (self.ivars().on_change)(true);
            }

            #[unsafe(method(onDeminiaturize:))]
            fn on_deminiaturize(&self, notification: &NSNotification) {
                if notification_is_panel(notification) {
                    return;
                }
                (self.ivars().on_change)(false);
            }
        }
    );

    impl WindowVisibilityObserver {
        fn new(mtm: MainThreadMarker, on_change: Rc<dyn Fn(bool)>) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(VisibilityObserverIvars { on_change });
            // SAFETY: NSObject's init on a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }
    }

    pub struct WindowVisibilityGuard {
        observer: Retained<WindowVisibilityObserver>,
    }

    impl Drop for WindowVisibilityGuard {
        fn drop(&mut self) {
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: self.observer is a valid registered observer object.
            unsafe { center.removeObserver(&self.observer) };
        }
    }

    pub fn watch_miniaturize(on_change: Rc<dyn Fn(bool)>) -> Option<WindowVisibilityGuard> {
        let mtm = MainThreadMarker::new()?;
        let observer = WindowVisibilityObserver::new(mtm, on_change);
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: observer responds to onMiniaturize: and onDeminiaturize: and is removed on Drop.
        unsafe {
            center.addObserver_selector_name_object(
                &observer,
                sel!(onMiniaturize:),
                Some(NSWindowDidMiniaturizeNotification),
                None,
            );
            center.addObserver_selector_name_object(
                &observer,
                sel!(onDeminiaturize:),
                Some(NSWindowDidDeminiaturizeNotification),
                None,
            );
        }
        Some(WindowVisibilityGuard { observer })
    }

    // -------------------------------------------------------------------------
    // System notifications (`UNUserNotificationCenter`)
    // -------------------------------------------------------------------------

    static NOTIFY_SEQ: AtomicU64 = AtomicU64::new(1);
    static ON_NOTIFICATION_CLICK: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

    fn has_bundle() -> bool {
        notify::bundled() && NSBundle::mainBundle().bundleIdentifier().is_some()
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = ()]
        struct NotificationDelegate;

        unsafe impl NSObjectProtocol for NotificationDelegate {}

        unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                _response: &UNNotificationResponse,
                done: &block2::DynBlock<dyn Fn()>,
            ) {
                let on_click = ON_NOTIFICATION_CLICK
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                if let Some(on_click) = on_click {
                    on_click();
                }
                done.call(());
            }

            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                done.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
            }
        }
    );

    impl NotificationDelegate {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(());
            // SAFETY: NSObject's init on a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }
    }

    impl Notifications {
        pub fn init() -> Arc<Self> {
            let _ = has_bundle();
            Arc::new(Self)
        }

        pub fn install_delegate(on_click: Arc<dyn Fn() + Send + Sync>) {
            if !has_bundle() {
                return;
            }
            if let Ok(mut slot) = ON_NOTIFICATION_CLICK.lock() {
                *slot = Some(on_click);
            }
            let center = UNUserNotificationCenter::currentNotificationCenter();
            static INSTALLED: OnceLock<()> = OnceLock::new();
            INSTALLED.get_or_init(|| {
                let delegate = NotificationDelegate::new();
                center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                std::mem::forget(delegate);
                let done = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
                center.requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                    &done,
                );
            });
        }
    }

    impl Notifier for Notifications {
        fn send(&self, note: &Note) {
            if !has_bundle() {
                return;
            }
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&note.title));
            content.setBody(&NSString::from_str(&note.body));
            content.setSound(Some(&UNNotificationSound::defaultSound()));
            content.setThreadIdentifier(&NSString::from_str("lobocode"));
            let seq = NOTIFY_SEQ.fetch_add(1, Ordering::Relaxed);
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            let identifier = NSString::from_str(&format!("lobocode-{now_ms}-{seq}"));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &identifier,
                &content,
                None,
            );
            center.addNotificationRequest_withCompletionHandler(&request, None);
        }
    }

    // -------------------------------------------------------------------------
    // Menu bar item (`NSStatusBar`)
    // -------------------------------------------------------------------------

    struct TargetIvars {
        status_item: RefCell<Option<Retained<NSStatusItem>>>,
        actions: MenuActions,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = TargetIvars]
        struct MenuBarTarget;

        impl MenuBarTarget {
            #[unsafe(method(onStatusClick:))]
            fn on_status_click(&self, _sender: Option<&AnyObject>) {
                let mtm = MainThreadMarker::from(self);
                let app = NSApplication::sharedApplication(mtm);
                let right_click = app.currentEvent().is_some_and(|event| {
                    let kind = event.r#type();
                    kind == NSEventType::RightMouseUp
                        || (kind == NSEventType::LeftMouseUp
                            && event.modifierFlags().contains(NSEventModifierFlags::Control))
                });
                if right_click {
                    self.show_context_menu(mtm);
                } else if (self.ivars().actions.is_visible)() && app.isActive() {
                    (self.ivars().actions.hide)();
                } else {
                    (self.ivars().actions.show)();
                }
            }

            #[unsafe(method(onShowOrHide:))]
            fn on_show_or_hide(&self, _sender: Option<&AnyObject>) {
                if (self.ivars().actions.is_visible)() {
                    (self.ivars().actions.hide)();
                } else {
                    (self.ivars().actions.show)();
                }
            }

            #[unsafe(method(onSettings:))]
            fn on_settings(&self, _sender: Option<&AnyObject>) {
                (self.ivars().actions.settings)();
            }

            #[unsafe(method(onQuit:))]
            fn on_quit(&self, _sender: Option<&AnyObject>) {
                (self.ivars().actions.quit)();
            }
        }
    );

    impl MenuBarTarget {
        fn new(mtm: MainThreadMarker, actions: MenuActions) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(TargetIvars {
                status_item: RefCell::new(None),
                actions,
            });
            // SAFETY: NSObject's init on a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }

        fn show_context_menu(&self, mtm: MainThreadMarker) {
            let Some(item) = self.ivars().status_item.borrow().clone() else {
                return;
            };
            let Some(button) = item.button(mtm) else {
                return;
            };
            let menu = NSMenu::new(mtm);
            let empty = NSString::from_str("");

            let toggle_label = if (self.ivars().actions.is_visible)() {
                "Hide lobocode"
            } else {
                "Show lobocode"
            };
            let toggle = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(toggle_label),
                    Some(sel!(onShowOrHide:)),
                    &empty,
                )
            };
            unsafe { toggle.setTarget(Some(self)) };
            menu.addItem(&toggle);

            let settings = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str("Settings…"),
                    Some(sel!(onSettings:)),
                    &empty,
                )
            };
            unsafe { settings.setTarget(Some(self)) };
            menu.addItem(&settings);

            menu.addItem(&NSMenuItem::separatorItem(mtm));

            let quit = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str("Quit lobocode"),
                    Some(sel!(onQuit:)),
                    &NSString::from_str("q"),
                )
            };
            unsafe { quit.setTarget(Some(self)) };
            menu.addItem(&quit);

            item.setMenu(Some(&menu));
            // SAFETY: button is a valid NSStatusBarButton on the main thread with our menu attached.
            unsafe { button.performClick(None) };
            item.setMenu(None);
        }
    }

    pub struct MenuBar {
        item: Retained<NSStatusItem>,
        target: Retained<MenuBarTarget>,
        last: RefCell<Option<tray::Look>>,
    }

    impl MenuBar {
        pub fn install(actions: MenuActions) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let bar = NSStatusBar::systemStatusBar();
            let item = bar.statusItemWithLength(NSVariableStatusItemLength);
            let target = MenuBarTarget::new(mtm, actions);
            *target.ivars().status_item.borrow_mut() = Some(item.clone());
            if let Some(button) = item.button(mtm) {
                button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
                unsafe {
                    button.setTarget(Some(&target));
                    button.setAction(Some(sel!(onStatusClick:)));
                }
                button.setImagePosition(NSCellImagePosition::ImageLeading);
            }
            Some(Self {
                item,
                target,
                last: RefCell::new(None),
            })
        }

        pub fn update(&self, panel: &PanelState) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let next = tray::look(panel);
            let (icon_changed, title_changed) = {
                let prev = self.last.borrow();
                tray::changes(prev.as_ref(), &next)
            };
            if !icon_changed && !title_changed {
                return;
            }
            if let Some(button) = self.item.button(mtm) {
                if icon_changed {
                    let (rgba, w, h, template) =
                        icons::tray_icon(&panel.phase, panel.boot_progress);
                    if let Some(size) = tiny_skia::IntSize::from_wh(w, h)
                        && let Some(pixmap) = tiny_skia::Pixmap::from_vec(rgba, size)
                        && let Ok(png) = pixmap.encode_png()
                    {
                        let data = NSData::with_bytes(&png);
                        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
                            image.setSize(NSSize::new(18.0, 18.0));
                            image.setTemplate(template);
                            button.setImage(Some(&image));
                        }
                    }
                }
                if title_changed {
                    button.setTitle(&NSString::from_str(&panel.menu_text));
                }
            }
            *self.last.borrow_mut() = Some(next);
        }
    }

    impl Drop for MenuBar {
        fn drop(&mut self) {
            *self.target.ivars().status_item.borrow_mut() = None;
            if let Some(mtm) = MainThreadMarker::new()
                && let Some(button) = self.item.button(mtm)
            {
                unsafe {
                    button.setTarget(None);
                    button.setAction(None);
                }
            }
            let bar = NSStatusBar::systemStatusBar();
            bar.removeStatusItem(&self.item);
        }
    }

    // -------------------------------------------------------------------------
    // Quit lifecycle (`applicationShouldTerminate:`)
    // -------------------------------------------------------------------------

    thread_local! {
        static ON_QUIT: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    }

    extern "C-unwind" fn application_should_terminate(
        _this: &AnyObject,
        _cmd: Sel,
        _sender: &NSApplication,
    ) -> NSApplicationTerminateReply {
        if QUIT_APPROVED.load(Ordering::SeqCst) {
            return NSApplicationTerminateReply::TerminateNow;
        }
        let on_quit = ON_QUIT.with(|slot| slot.borrow().clone());
        if let Some(on_quit) = on_quit {
            on_quit();
        }
        NSApplicationTerminateReply::TerminateCancel
    }

    pub fn install_terminate_hook(on_quit: Rc<dyn Fn()>) -> std::result::Result<(), &'static str> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err("not on main thread");
        };
        let app = NSApplication::sharedApplication(mtm);
        let Some(delegate) = app.delegate() else {
            return Err("application delegate missing");
        };
        let sel = sel!(applicationShouldTerminate:);
        if delegate.respondsToSelector(sel) {
            return Err("delegate already answers applicationShouldTerminate:");
        }
        let obj: &AnyObject = AsRef::<AnyObject>::as_ref(&*delegate);
        let cls: *const AnyClass = obj.class();
        // SAFETY: `application_should_terminate` matches the exact ObjC ABI and encoding `Q@:@`
        // for `- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender`.
        let imp: Imp = unsafe {
            std::mem::transmute::<
                extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &NSApplication,
                ) -> NSApplicationTerminateReply,
                Imp,
            >(application_should_terminate)
        };
        let added = unsafe {
            objc2::ffi::class_addMethod(cls as *mut AnyClass, sel, imp, c"Q@:@".as_ptr())
        };
        if !added.as_bool() {
            return Err("class_addMethod failed");
        }
        ON_QUIT.with(|slot| *slot.borrow_mut() = Some(on_quit));
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{MenuActions, Notifications};
    use crate::{
        backend::Result,
        notify::Notifier,
        types::{AppError, Note, PanelState},
    };
    use std::{path::Path, rc::Rc, sync::Arc};

    fn macos_only() -> AppError {
        AppError {
            kind: "app".into(),
            message: "Only available on macOS.".into(),
        }
    }

    pub fn copy_text(_text: &str) -> Result<()> {
        Err(macos_only())
    }

    pub fn reveal(_path: &Path) -> Result<()> {
        Err(macos_only())
    }

    pub fn open(_path: &Path) -> Result<()> {
        Err(macos_only())
    }

    pub fn activate_app() {}

    pub fn window_is_miniaturized() -> bool {
        false
    }

    pub struct WindowVisibilityGuard;

    pub fn watch_miniaturize(_on_change: Rc<dyn Fn(bool)>) -> Option<WindowVisibilityGuard> {
        None
    }

    impl Notifications {
        pub fn init() -> Arc<Self> {
            Arc::new(Self)
        }

        pub fn install_delegate(_on_click: Arc<dyn Fn() + Send + Sync>) {}
    }

    impl Notifier for Notifications {
        fn send(&self, _note: &Note) {}
    }

    pub struct MenuBar;

    impl MenuBar {
        pub fn install(_actions: MenuActions) -> Option<Self> {
            None
        }

        pub fn update(&self, _panel: &PanelState) {}
    }

    pub fn install_terminate_hook(_on_quit: Rc<dyn Fn()>) -> std::result::Result<(), &'static str> {
        Ok(())
    }
}

pub use imp::{
    MenuBar, activate_app, copy_text, install_terminate_hook, open, reveal, watch_miniaturize,
    window_is_miniaturized,
};
