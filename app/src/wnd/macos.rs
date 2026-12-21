//! macOS 갈래, 창 하나 = NSWindow + KilhoUI View(contentView 에 부착), 모든 창이 NSApplication 런루프 위 (D3.22)
//! HWND = NSWindow 포인터(klib-dialog 부모와 같은 값), 크기 = 포인트(CSS px 그대로, Retina 배율은 AppKit)
//! 창 이벤트 = 공용 대리자 WinDelegate(포인터로 자기 창을 찾음), 앱 이벤트(Finder 열기, ⌘Q, Finder 서비스) = AppDelegate
//! 종료 = 보이는 창이 하나도 남지 않을 때 런루프 정지(run 이 돌아온 뒤 main 이 작업 정리)
//! 모달 = owner 로 연 창이 살아 있는 동안 owner 의 입력 차단(ZipManiaWindow sendEvent:), Windows EnableWindow(false) 자리

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

use block2::RcBlock;
use kilhoui::View;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationTerminateReply, NSBackingStoreType,
    NSDragOperation, NSDraggingInfo, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem,
    NSPasteboard, NSPasteboardTypeFileURL, NSResponder, NSScreen, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotification, NSPoint, NSRect, NSSize, NSString, NSTimer, NSURL,
};

use super::{Handler, MenuItem, NoHandler, Spec};
use crate::settings::Settings;

/// 창 식별자 = NSWindow 포인터
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HWND(pub *mut c_void);

impl Default for HWND {
    fn default() -> Self {
        HWND(std::ptr::null_mut())
    }
}

/// 사용자 메시지 인자(Windows 와 같은 모양), 우리 메시지는 늘 0
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct WPARAM(pub usize);
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct LPARAM(pub isize);

/// 사용자 메시지 시작 번호(Windows WM_APP 과 같은 값)
pub const WM_APP: u32 = 0x8000;

/// 창 사각형, 화면 좌표(왼쪽 위 원점, 포인트)
#[derive(Clone, Copy, Debug, Default)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// 창 하나
pub struct Window {
    pub hwnd: HWND,
    pub view: View,
    pub min_size: Cell<(i32, i32)>,
    pub owner: Option<HWND>,
    closing: Cell<bool>,
    ns: Retained<NSWindow>,
    _caption: klib_caption::Caption,
    handler: Box<dyn Handler>,
}

thread_local! {
    static RTL: Cell<bool> = const { Cell::new(false) };
    static WINDOWS: RefCell<HashMap<isize, Rc<Window>>> = RefCell::new(HashMap::new());
    static TIMERS: RefCell<HashMap<(isize, usize), Retained<NSTimer>>> = RefCell::new(HashMap::new());
    static WIN_DELEGATE: RefCell<Option<Retained<WinDelegate>>> = const { RefCell::new(None) };
    static APP_DELEGATE: RefCell<Option<Retained<AppDelegate>>> = const { RefCell::new(None) };
    static MENU_TARGET: RefCell<Option<Retained<MenuTarget>>> = const { RefCell::new(None) };
    static PICKED: Cell<u32> = const { Cell::new(0) };
    static OPEN_FILES: RefCell<Option<Rc<dyn Fn(Vec<String>)>>> = const { RefCell::new(None) };
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("AppKit 은 메인 스레드 전용")
}

fn key_of(obj: &AnyObject) -> isize {
    obj as *const AnyObject as isize
}

/// 알림의 대상 창
fn window_of_note(note: &NSNotification) -> Option<Rc<Window>> {
    let obj = note.object()?;
    get(HWND(key_of(&obj) as *mut c_void))
}

/// owner 가 이 창인 살아 있는 창(모달 하위), 있으면 이 창은 잠김
fn modal_child_of(key: isize) -> Option<Rc<Window>> {
    all().into_iter().find(|w| !w.closing.get() && w.owner.map(|o| o.0 as isize) == Some(key))
}

/// 잠긴 창에서 버릴 입력(마우스 누름/뗌/끌기, 키, 휠)
fn is_input(ev: &NSEvent) -> bool {
    matches!(
        ev.r#type(),
        NSEventType::LeftMouseDown
            | NSEventType::LeftMouseUp
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp
            | NSEventType::KeyDown
            | NSEventType::KeyUp
            | NSEventType::ScrollWheel
    )
}

/// 잠긴 창 = 하위 창을 앞으로, 하위 창이 아직 숨김이면 그대로
fn raise_child(child: &Window) {
    if child.ns.isVisible() {
        child.ns.makeKeyAndOrderFront(None);
    }
}

/// 닫기 허용 여부, 모달 하위 창이 있으면 거부 + 하위 창을 앞으로, 아니면 Handler::close
fn should_close(sender: &NSWindow) -> bool {
    if let Some(child) = modal_child_of(key_of(sender)) {
        raise_child(&child);
        return false;
    }
    match get(HWND(key_of(sender) as *mut c_void)) {
        Some(w) => w.handler.close(&w),
        None => true,
    }
}

define_class!(
    // SAFETY: NSWindow 를 그대로 물려받고 sendEvent: 만 덮음, 필드 없음
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZipManiaWindow"]
    struct ZmWindow;

    impl ZmWindow {
        /// 모달 하위 창이 있으면 입력 버림 + 하위 창을 앞으로
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if is_input(event) {
                if let Some(child) = modal_child_of(self as *const Self as isize) {
                    if event.r#type() == NSEventType::LeftMouseDown {
                        raise_child(&child);
                    }
                    return;
                }
            }
            // SAFETY: NSWindow 의 원래 처리
            unsafe {
                let _: () = msg_send![super(self), sendEvent: event];
            }
        }
    }
);

define_class!(
    // SAFETY: NSObject 를 그대로 물려받고 필드 없음
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZipManiaWindowDelegate"]
    struct WinDelegate;

    unsafe impl NSObjectProtocol for WinDelegate {}

    unsafe impl NSWindowDelegate for WinDelegate {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            should_close(sender)
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, note: &NSNotification) {
            if let Some(w) = window_of_note(note) {
                destroyed(&w);
            }
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, note: &NSNotification) {
            if let Some(w) = window_of_note(note) {
                w.place_view();
                if !w.ns.isMiniaturized() {
                    let (cw, ch) = w.content_size();
                    w.handler.sized(&w, cw, ch, w.ns.isZoomed());
                }
            }
        }

        #[unsafe(method(windowWillResize:toSize:))]
        fn window_will_resize(&self, sender: &NSWindow, size: NSSize) -> NSSize {
            let Some(w) = get(HWND(key_of(sender) as *mut c_void)) else { return size };
            let (mw, mh) = w.min_size.get();
            let frame = sender.frame();
            let content = sender.contentRectForFrameRect(frame);
            let (dw, dh) = (frame.size.width - content.size.width, frame.size.height - content.size.height);
            NSSize::new(size.width.max(mw as f64 + dw), size.height.max(mh as f64 + dh))
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, note: &NSNotification) {
            if let Some(w) = window_of_note(note) {
                if let Some(child) = modal_child_of(w.hwnd.0 as isize) {
                    raise_child(&child);
                    return;
                }
                w.view.take_focus();
                w.handler.activate(&w, true);
            }
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, note: &NSNotification) {
            if let Some(w) = window_of_note(note) {
                w.handler.activate(&w, false);
            }
        }
    }

    // 창이 registerForDraggedTypes 한 뒤 대리자로 넘기는 끌어 놓기 메시지
    impl WinDelegate {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            drop_files(info)
        }
    }
);

define_class!(
    // SAFETY: NSObject 를 그대로 물려받고 필드 없음
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZipManiaAppDelegate"]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        /// Finder 열기(더블클릭, 끌어다 Dock), argv 가 아니라 이 이벤트로 온다, 열기/풀기는 --launch 가 정함 (D3.22, D3.41)
        #[unsafe(method(application:openURLs:))]
        fn application_open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            let mut paths = Vec::new();
            for i in 0..urls.count() {
                if let Some(p) = urls.objectAtIndex(i).path() {
                    paths.push(p.to_string());
                }
            }
            if !paths.is_empty() {
                launch_args(std::iter::once("--launch".to_string()).chain(paths).collect());
            }
        }

        /// ⌘Q, Dock 종료 = 창을 하나씩 닫는다(close 가 거부하면 거기서 멈춤), 프로세스 종료는 런루프 정지 뒤 main
        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            for w in all() {
                if w.ns.isVisible() && !w.handler.close(&w) {
                    return NSApplicationTerminateReply::TerminateCancel;
                }
            }
            for w in all() {
                w.ns.close();
            }
            stop_run_loop();
            NSApplicationTerminateReply::TerminateCancel
        }

        /// Dock 아이콘 클릭, 보이는 창이 없으면 숨긴 메인 창을 보인다
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn application_should_handle_reopen(&self, _app: &NSApplication, has_visible: bool) -> bool {
            if !has_visible {
                if let Some(w) = all().into_iter().next() {
                    w.focus();
                }
            }
            true
        }
    }

    // Finder 서비스(빠른 동작), Info.plist NSServices 의 NSMessage 와 같은 이름 (D3.22)
    impl AppDelegate {
        #[unsafe(method(compress:userData:error:))]
        fn service_compress(&self, pb: &NSPasteboard, _data: *mut c_void, _err: *mut c_void) {
            let paths = file_paths(pb);
            if !paths.is_empty() {
                launch_args(std::iter::once("--compress".to_string()).chain(paths).collect());
            }
        }

        /// 하나 = 해제 창, 여럿 = 각자 이름 폴더에 차례로
        #[unsafe(method(extract:userData:error:))]
        fn service_extract(&self, pb: &NSPasteboard, _data: *mut c_void, _err: *mut c_void) {
            let paths = file_paths(pb);
            let switch = match paths.len() {
                0 => return,
                1 => "--extract",
                _ => "--extract-each-newfolder",
            };
            launch_args(std::iter::once(switch.to_string()).chain(paths).collect());
        }
    }
);

/// Finder 에서 온 명령줄 인자(실행 파일 이름 제외) → on_open_files 가 건 곳
fn launch_args(args: Vec<String>) {
    let hook = OPEN_FILES.with(|h| h.borrow().clone());
    if let (Some(f), false) = (hook, args.is_empty()) {
        f(args);
    }
}

define_class!(
    // SAFETY: NSObject 를 그대로 물려받고 필드 없음
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZipManiaMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        /// 팝업 메뉴에서 고른 줄의 태그
        #[unsafe(method(pick:))]
        fn pick(&self, sender: &NSMenuItem) {
            PICKED.with(|p| p.set(sender.tag() as u32));
        }
    }
);

/// 끌어 놓은 파일 → 놓인 창의 Handler::files_dropped, 받았으면 true
fn drop_files(info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
    let paths = file_paths(&info.draggingPasteboard());
    let Some(dest) = info.draggingDestinationWindow() else { return false };
    let Some(w) = get(HWND(Retained::as_ptr(&dest) as *mut c_void)) else { return false };
    if paths.is_empty() {
        return false;
    }
    w.handler.files_dropped(&w, paths);
    true
}

/// 붙여넣기 판의 파일 경로들(file URL 만), 끌어 놓기와 서비스 공용
fn file_paths(pb: &NSPasteboard) -> Vec<String> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    let opts: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
    // SAFETY: NSURL 클래스만 요청, 돌아오는 것은 NSURL 배열
    let Some(objs) = (unsafe { pb.readObjectsForClasses_options(&classes, Some(&opts)) }) else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..objs.count() {
        let obj = objs.objectAtIndex(i);
        if let Some(url) = obj.downcast_ref::<NSURL>() {
            if url.isFileURL() {
                if let Some(p) = url.path() {
                    out.push(p.to_string());
                }
            }
        }
    }
    out
}

/// 글 방향(앱 전체) = 캡션 거울
pub fn set_rtl(rtl: bool) {
    RTL.with(|r| r.set(rtl));
    klib_caption::set_rtl(rtl);
}

/// 앱 객체 준비(보통 앱, 메뉴 막대, 앱 대리자), 창을 만들기 전에 한 번
/// 캡션 바탕, macOS = 타이틀바가 앱 외관을 따르므로 할 일 없음
pub fn set_caption_color(_color: Option<u32>) {}

pub fn init_process() {
    klib_caption::set_style(klib_caption::Style::Windows);
    let mtm = mtm();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    install_menu(&app, &crate::update::language(), mtm);
    let delegate: Retained<AppDelegate> = unsafe { msg_send![AppDelegate::alloc(mtm), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // SAFETY: 서비스 처리 객체 = 상주하는 앱 대리자
    unsafe {
        let _: () = msg_send![&*app, setServicesProvider: &*delegate];
    }
    APP_DELEGATE.with(|d| *d.borrow_mut() = Some(delegate));
    let wd: Retained<WinDelegate> = unsafe { msg_send![WinDelegate::alloc(mtm), init] };
    WIN_DELEGATE.with(|d| *d.borrow_mut() = Some(wd));
    let target: Retained<MenuTarget> = unsafe { msg_send![MenuTarget::alloc(mtm), init] };
    MENU_TARGET.with(|t| *t.borrow_mut() = Some(target));
}

/// Finder 에서 온 명령줄 인자를 받을 곳(스위치 + 경로들), main 이 한 번 건다
pub fn on_open_files(f: impl Fn(Vec<String>) + 'static) {
    OPEN_FILES.with(|h| *h.borrow_mut() = Some(Rc::new(f)));
}

/// 메뉴 막대 한 줄, 단축키 글자는 소문자(대문자 = Shift)
fn add_item(menu: &NSMenu, title: &str, action: objc2::runtime::Sel, key: &str, mods: Option<NSEventModifierFlags>, mtm: MainThreadMarker) {
    // SAFETY: 응답자 사슬의 표준 설렉터
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
    };
    if let Some(m) = mods {
        item.setKeyEquivalentModifierMask(m);
    }
    menu.addItem(&item);
}

/// 메뉴 막대(앱 / 편집 / 윈도우), 없으면 ⌘Q, ⌘W, ⌘C, ⌘V 가 없다, 편집 줄은 대상 없음(첫 응답자 = KilhoUI 뷰)
fn install_menu(app: &NSApplication, lang: &str, mtm: MainThreadMarker) {
    let t = |k: &'static str| zipmania_i18n::text(k, lang).to_string();
    let name = zipmania_i18n::text("app.name", lang).to_string();
    let with_name = |k: &'static str| t(k).replace("{name}", &name);
    let bar = NSMenu::new(mtm);

    let app_menu = NSMenu::new(mtm);
    add_item(&app_menu, &with_name("mac.menu.hide"), sel!(hide:), "h", None, mtm);
    add_item(&app_menu, &t("mac.menu.hideOthers"), sel!(hideOtherApplications:), "h", Some(NSEventModifierFlags::Command | NSEventModifierFlags::Option), mtm);
    add_item(&app_menu, &t("mac.menu.showAll"), sel!(unhideAllApplications:), "", None, mtm);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(&app_menu, &with_name("mac.menu.quit"), sel!(terminate:), "q", None, mtm);
    let app_item = NSMenuItem::new(mtm);
    app_item.setSubmenu(Some(&app_menu));
    bar.addItem(&app_item);

    let edit_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&t("mac.menu.edit")));
    add_item(&edit_menu, &t("mac.menu.undo"), sel!(undo:), "z", None, mtm);
    add_item(&edit_menu, &t("mac.menu.redo"), sel!(redo:), "z", Some(NSEventModifierFlags::Command | NSEventModifierFlags::Shift), mtm);
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(&edit_menu, &t("mac.menu.cut"), sel!(cut:), "x", None, mtm);
    add_item(&edit_menu, &t("mac.menu.copy"), sel!(copy:), "c", None, mtm);
    add_item(&edit_menu, &t("mac.menu.paste"), sel!(paste:), "v", None, mtm);
    add_item(&edit_menu, &t("mac.menu.delete"), sel!(delete:), "", None, mtm);
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(&edit_menu, &t("mac.menu.selectAll"), sel!(selectAll:), "a", None, mtm);
    let edit_item = NSMenuItem::new(mtm);
    edit_item.setSubmenu(Some(&edit_menu));
    bar.addItem(&edit_item);

    let win_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&t("mac.menu.window")));
    add_item(&win_menu, &t("mac.menu.minimize"), sel!(performMiniaturize:), "m", None, mtm);
    add_item(&win_menu, &t("mac.menu.close"), sel!(performClose:), "w", None, mtm);
    let win_item = NSMenuItem::new(mtm);
    win_item.setSubmenu(Some(&win_menu));
    bar.addItem(&win_item);

    app.setMainMenu(Some(&bar));
    app.setWindowsMenu(Some(&win_menu));
}

/// 숨긴 창 + View, 부르는 쪽이 html/css 를 싣고 wire 한 뒤 show 한다
/// owner = 그 창 가운데에 놓음 + 이 창이 살아 있는 동안 owner 입력 차단(ZmWindow) (D3.22)
pub fn create(spec: &Spec, handler: Option<Box<dyn Handler>>) -> Rc<Window> {
    let mtm = mtm();
    let mut style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
    if !spec.dialog {
        style |= NSWindowStyleMask::Miniaturizable;
    }
    if spec.resizable {
        style |= NSWindowStyleMask::Resizable;
    }
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(spec.width as f64, spec.height as f64));
    // SAFETY: 메인 스레드에서 창 하나, ZmWindow = 필드 없는 NSWindow 하위 클래스
    let ns: Retained<NSWindow> = unsafe {
        let w: Retained<ZmWindow> = msg_send![
            ZmWindow::alloc(mtm),
            initWithContentRect: frame,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ];
        Retained::into_super(w)
    };
    // 닫아도 객체는 Window 가 쥔다(닫힌 뒤 해제 = 우리 Drop)
    unsafe { ns.setReleasedWhenClosed(false) };
    ns.setTitle(&NSString::from_str(spec.title));
    WIN_DELEGATE.with(|d| {
        if let Some(d) = d.borrow().as_ref() {
            ns.setDelegate(Some(ProtocolObject::from_ref(&**d)));
        }
    });
    let cap_opts = klib_caption::Options {
        resizable: spec.resizable,
        dialog: spec.dialog,
        minimize: !spec.dialog,
        maximize: !spec.dialog && spec.resizable,
        show_icon: false,
        ..Default::default()
    };
    let hwnd = HWND(Retained::as_ptr(&ns) as *mut c_void);
    let caption = klib_caption::Caption::attach(hwnd.0 as isize, cap_opts);
    place_initial(&ns, spec.owner);

    let view = View::new().expect("KilhoUI View 생성 실패");
    let win = Rc::new(Window {
        hwnd,
        view,
        min_size: Cell::new((spec.min_width, spec.min_height)),
        owner: spec.owner,
        closing: Cell::new(false),
        ns,
        _caption: caption,
        handler: handler.unwrap_or(Box::new(NoHandler)),
    });
    WINDOWS.with(|w| w.borrow_mut().insert(hwnd.0 as isize, win.clone()));
    win
}

/// 처음 자리 = owner 가 보이면 그 가운데, 아니면 화면 가운데, 같은 자리에 우리 창이 있으면 계단식 (D3.19)
fn place_initial(ns: &NSWindow, owner: Option<HWND>) {
    let owner_frame = owner.and_then(get).filter(|o| o.ns.isVisible()).map(|o| o.ns.frame());
    match owner_frame {
        Some(of) => {
            let f = ns.frame();
            let x = of.origin.x + (of.size.width - f.size.width) / 2.0;
            let y = of.origin.y + (of.size.height - f.size.height) / 2.0;
            ns.setFrameOrigin(NSPoint::new(x, y));
        }
        None => ns.center(),
    }
    let taken: Vec<NSPoint> = all().iter().filter(|w| w.ns.isVisible()).map(|w| w.ns.frame().origin).collect();
    let near = |a: f64, b: f64| (a - b).abs() <= 4.0;
    let mut origin = ns.frame().origin;
    let mut guard = 0;
    while guard < 20 && taken.iter().any(|t| near(t.x, origin.x) && near(t.y, origin.y)) {
        origin = NSPoint::new(origin.x + 24.0, origin.y - 24.0);
        guard += 1;
    }
    ns.setFrameOrigin(origin);
}

impl Window {
    /// View 를 contentView 에 붙이고 표시, wire 가 끝난 뒤에 부른다
    pub fn show(&self) {
        if let Some(host) = self.ns.contentView() {
            // SAFETY: 이 스레드가 가진 살아 있는 NSView
            let _ = unsafe { self.view.attach(Retained::as_ptr(&host) as *mut c_void) };
        }
        self.place_view();
        self.ns.makeKeyAndOrderFront(None);
        activate_app();
    }

    /// 뷰 = contentView 전체
    fn place_view(&self) {
        let (w, h) = self.content_size();
        self.view.set_bounds(0, 0, w, h);
    }

    fn content_size(&self) -> (i32, i32) {
        match self.ns.contentView() {
            Some(v) => {
                let s = v.bounds().size;
                (s.width.round() as i32, s.height.round() as i32)
            }
            None => (0, 0),
        }
    }

    pub fn set_title(&self, title: &str) {
        self.ns.setTitle(&NSString::from_str(title));
    }

    /// 닫기 요청(windowShouldClose → Handler::close 거침), 메인 큐로 미룸 = Windows PostMessage(WM_CLOSE) 와 같은 의미
    /// 리스너 안에서 바로 닫으면 엔진이 해제된 뷰를 이어서 씀 (D3.22)
    pub fn close(&self) {
        let ctx = self.hwnd.0 as isize as *mut c_void;
        // SAFETY: 메인 큐는 프로세스 수명 동안 산다, ctx 는 창 키 값(포인터로 쓰지 않음)
        unsafe { dispatch_async_f(&_dispatch_main_q as *const c_void, ctx, deliver_close) };
    }

    /// 최소화 복원 + 표시 + 앞으로
    pub fn focus(&self) {
        if self.ns.isMiniaturized() {
            self.ns.deminiaturize(None);
        }
        if !self.ns.isVisible() {
            self.show();
        } else {
            self.ns.makeKeyAndOrderFront(None);
            activate_app();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.ns.isVisible()
    }

    pub fn maximize(&self) {
        if !self.ns.isZoomed() {
            self.ns.zoom(None);
        }
    }

    /// 뷰 좌표 그대로(맥의 팝업 메뉴는 마우스 자리에 뜬다)
    pub fn client_to_screen(&self, x: f32, y: f32) -> (i32, i32) {
        (x as i32, y as i32)
    }

    /// 마우스 자리에 팝업 메뉴, 고른 항목 id, 닫으면 None, 리스너 안에서 그대로 부른다(모달 추적)
    pub fn popup_menu(&self, _x: i32, _y: i32, items: &[MenuItem<'_>]) -> Option<u32> {
        let mtm = mtm();
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let target = MENU_TARGET.with(|t| t.borrow().clone())?;
        for it in items {
            if it.id == 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            }
            // SAFETY: pick: 은 MenuTarget 의 설렉터, 단축키 없음
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(it.label), Some(sel!(pick:)), &NSString::new())
            };
            item.setTag(it.id as isize);
            item.setEnabled(it.enabled);
            // SAFETY: 대상은 thread_local 에 상주
            unsafe { item.setTarget(Some(&target)) };
            menu.addItem(&item);
        }
        PICKED.with(|p| p.set(0));
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
        let picked = PICKED.with(|p| p.get());
        (picked != 0).then_some(picked)
    }

    /// 콘텐츠 크기 변경(포인트) + 최소 크기 갱신 + 화면 가운데, 폼↔진행 전환용
    pub fn resize_to(&self, w: i32, h: i32) {
        let (mw, mh) = self.min_size.get();
        self.min_size.set((mw.min(w), mh.min(h)));
        self.ns.setContentSize(NSSize::new(w as f64, h as f64));
        self.ns.center();
    }

    /// 맥은 드래그 모달 루프가 없어 할 일 없음
    pub fn release_mouse(&self) {}

    /// Finder 파일 드롭 받기, Handler::files_dropped 로 온다
    pub fn accept_files(&self) {
        // SAFETY: AppKit 이 내보내는 붙여넣기 판 형식 상수
        let ty = unsafe { NSPasteboardTypeFileURL };
        self.ns.registerForDraggedTypes(&NSArray::from_slice(&[ty]));
    }

    /// 창 사각형(화면 좌표, 왼쪽 위 원점)
    pub fn rect(&self) -> RECT {
        let f = self.ns.frame();
        let screen_h = NSScreen::mainScreen(mtm()).map(|s| s.frame().size.height).unwrap_or(0.0);
        let top = screen_h - (f.origin.y + f.size.height);
        RECT {
            left: f.origin.x as i32,
            top: top as i32,
            right: (f.origin.x + f.size.width) as i32,
            bottom: (top + f.size.height) as i32,
        }
    }
}

/// 앱을 앞으로(14 이전에도 있는 옛 API, 최소 12)
#[allow(deprecated)]
fn activate_app() {
    NSApplication::sharedApplication(mtm()).activateIgnoringOtherApps(true);
}

/// windowWillClose 처리 = 잠금 해제(closing) → 타이머 정리 → Handler::destroyed → 목록에서 제거 → 보이는 창이 없으면 런루프 정지
fn destroyed(w: &Rc<Window>) {
    w.closing.set(true);
    let key = w.hwnd.0 as isize;
    TIMERS.with(|t| {
        t.borrow_mut().retain(|(h, _), timer| {
            if *h == key {
                timer.invalidate();
                false
            } else {
                true
            }
        })
    });
    if let Some(owner) = w.owner.and_then(get) {
        if owner.ns.isVisible() {
            owner.ns.makeKeyAndOrderFront(None);
        }
    }
    w.handler.destroyed(w);
    w.view.detach();
    WINDOWS.with(|m| m.borrow_mut().remove(&key));
    let others = all().into_iter().any(|o| o.hwnd != w.hwnd && o.ns.isVisible());
    if !others {
        stop_run_loop();
    }
}

/// run 의 app.run() 을 돌려보낸다, stop 은 다음 이벤트에서 먹으므로 빈 이벤트 하나를 넣는다
fn stop_run_loop() {
    let mtm = mtm();
    let app = NSApplication::sharedApplication(mtm);
    app.stop(None);
    let ev = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::ApplicationDefined,
        NSPoint::new(0.0, 0.0),
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        0,
        0,
    );
    if let Some(ev) = ev {
        app.postEvent_atStart(&ev, false);
    }
}

/// 창 타이머(ms 간격), Handler::timer 로 온다, 같은 id 는 다시 걸면 교체
pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    kill_timer(hwnd, id);
    let key = hwnd.0 as isize;
    let block = RcBlock::new(move |_t: std::ptr::NonNull<NSTimer>| {
        if let Some(w) = get(HWND(key as *mut c_void)) {
            w.handler.timer(&w, id);
        }
    });
    // SAFETY: 메인 스레드, 블록은 타이머가 쥔다
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(ms.max(1) as f64 / 1000.0, true, &block) };
    TIMERS.with(|t| t.borrow_mut().insert((key, id), timer));
}

/// 한 번만 부르는 지연 호출(ms 뒤, 메인 스레드), 실행 직후 앱 이벤트 기다리기용
pub fn run_later(ms: u32, f: impl FnOnce() + 'static) {
    let slot = RefCell::new(Some(f));
    let block = RcBlock::new(move |_t: std::ptr::NonNull<NSTimer>| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
    });
    // SAFETY: 메인 스레드, 블록은 타이머가 쥐고 한 번 뒤 풀린다
    let _ = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block) };
}

/// 창 타이머 떼기
pub fn kill_timer(hwnd: HWND, id: usize) {
    if let Some(timer) = TIMERS.with(|t| t.borrow_mut().remove(&(hwnd.0 as isize, id))) {
        timer.invalidate();
    }
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

extern "C" fn deliver(ctx: *mut c_void) {
    // SAFETY: post_message 가 Box 로 넘긴 값
    let (hwnd, msg) = *unsafe { Box::from_raw(ctx as *mut (isize, u32)) };
    if let Some(w) = get(HWND(hwnd as *mut c_void)) {
        w.handler.user(&w, msg, WPARAM(0), LPARAM(0));
    }
}

extern "C" fn deliver_close(ctx: *mut c_void) {
    if let Some(w) = get(HWND(ctx)) {
        w.ns.performClose(None);
    }
}

/// 사용자 메시지(WM_APP 이상)를 창 앞으로, 어느 스레드에서든(메인 큐), Handler::user 로 온다
pub fn post_message(hwnd: isize, msg: u32) {
    let ctx = Box::into_raw(Box::new((hwnd, msg))) as *mut c_void;
    // SAFETY: 메인 큐는 프로세스 수명 동안 산다, deliver 가 ctx 를 한 번 회수
    unsafe { dispatch_async_f(&_dispatch_main_q as *const c_void, ctx, deliver) };
}

/// 창 하나, 없으면 None, 목록 빌림은 조회 순간뿐
pub fn get(hwnd: HWND) -> Option<Rc<Window>> {
    WINDOWS.with(|w| w.borrow().get(&(hwnd.0 as isize)).cloned())
}

/// 살아 있는 창 전부(스냅샷)
pub fn all() -> Vec<Rc<Window>> {
    WINDOWS.with(|w| w.borrow().values().cloned().collect())
}

/// 주 화면 작업 영역 크기(포인트), 저장된 창 크기 clamp 용
pub fn primary_work_area() -> (i32, i32) {
    match NSScreen::mainScreen(mtm()) {
        Some(s) => {
            let f = s.visibleFrame();
            (f.size.width as i32, f.size.height as i32)
        }
        None => (1280, 800),
    }
}

/// 설정 저장 → 모든 창에 통지
pub fn broadcast_settings(s: &Settings) {
    crate::priority::set_enabled(s.low_priority);
    for w in all() {
        w.handler.settings_changed(&w, s);
    }
}

/// 런루프, 보이는 창이 하나도 남지 않을 때까지
pub fn run() {
    let app = NSApplication::sharedApplication(mtm());
    activate_app();
    app.run();
    WINDOWS.with(|w| w.borrow_mut().clear());
}
