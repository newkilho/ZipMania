//! Windows 갈래, 창 하나 = Win32 HWND + KilhoUI View, 모든 창이 메인 스레드 하나의 메시지 루프 위 (D3.19)
//! 생성 순서: 숨긴 창 → 캡션(klib-caption) → View 부착 → 화면 wire → show
//! 클라이언트 = 캡션(위, cap.height()) + 뷰(그 아래), Spec·sized·min_size 의 크기는 뷰 크기
//! 창은 Rc 로 공유, wndproc 는 GWLP_USERDATA 의 Rc 포인터로 자기 창을 찾는다, &mut 배포 금지(재진입)
//! 종료 = 보이는 창이 하나도 남지 않을 때(숨긴 메인 창은 세지 않는다)

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use kilhoui::View;
use windows::core::PCWSTR;
pub use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
pub use windows::Win32::UI::WindowsAndMessaging::WM_APP;
use windows::Win32::Foundation::{LRESULT, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, ScreenToClient, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{Handler, MenuItem, NoHandler, Spec};
use crate::settings::Settings;

/// 창 하나
pub struct Window {
    pub hwnd: HWND,
    pub view: View,
    pub min_size: Cell<(i32, i32)>,
    css: Cell<(i32, i32)>,
    pub owner: Option<HWND>,
    caption: klib_caption::Caption,
    cap_opts: klib_caption::Options,
    handler: Box<dyn Handler>,
}

thread_local! {
    static RTL: Cell<bool> = const { Cell::new(false) };
    static WINDOWS: RefCell<HashMap<isize, Rc<Window>>> = RefCell::new(HashMap::new());
    static CLASSES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static CAPTION_COLOR: Cell<Option<u32>> = const { Cell::new(None) };
}

/// 글 방향(앱 전체) = 캡션 거울 + 팝업 메뉴 거울
pub fn set_rtl(rtl: bool) {
    RTL.with(|r| r.set(rtl));
    klib_caption::set_rtl(rtl);
}

/// 캡션 바탕(앱 전체, None = Windows 기본 라이트/다크), 열린 창 전부 + 이후 창
pub fn set_caption_color(color: Option<u32>) {
    if CAPTION_COLOR.with(|c| c.replace(color)) == color {
        return;
    }
    let wins: Vec<Rc<Window>> = WINDOWS.with(|w| w.borrow().values().cloned().collect());
    for w in wins {
        w.caption.set_options(klib_caption::Options { caption_color: color, ..w.cap_opts });
    }
}

/// 프로세스 DPI 인식(Per-Monitor V2) + UI 스레드 STA(파일 대화상자, 셸 드래그) + 캡션 Windows 기본 모양, 창을 만들기 전에 한 번
pub fn init_process() {
    klib_caption::set_style(klib_caption::Style::Windows);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = OleInitialize(None);
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// with_icon = 캡션/작업 표시줄 아이콘, dialog 창은 없음
fn register_class(class: &'static str, with_icon: bool) {
    let already = CLASSES.with(|c| c.borrow().contains(&class));
    if already {
        return;
    }
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let name = wide(class);
        // 리소스 ID 1 = build.rs 가 넣은 앱 아이콘
        let icon = if with_icon { LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16)).unwrap_or_default() } else { HICON::default() };
        let wc = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst.into(),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(name.as_ptr()),
        };
        RegisterClassW(&wc);
    }
    CLASSES.with(|c| c.borrow_mut().push(class));
}

/// 숨긴 창 + View, 부르는 쪽이 html/css 를 싣고 wire 한 뒤 show 한다
/// owner 가 있으면 모달 = 열린 동안 owner 비활성, 파괴 시 복구(WM_DESTROY)
pub fn create(spec: &Spec, handler: Option<Box<dyn Handler>>) -> Rc<Window> {
    register_class(spec.class, !spec.dialog);
    // dialog = 닫기 버튼만, 캡션 아이콘 없음(WS_EX_DLGMODALFRAME)
    let mut style = WS_CAPTION | WS_SYSMENU;
    if spec.resizable {
        style |= WS_THICKFRAME;
    }
    if !spec.dialog {
        style |= WS_MINIMIZEBOX;
        if spec.resizable {
            style |= WS_MAXIMIZEBOX;
        }
    }
    let ex = if spec.dialog { WS_EX_DLGMODALFRAME } else { WINDOW_EX_STYLE(0) };
    let cap_opts = klib_caption::Options {
        resizable: spec.resizable,
        dialog: spec.dialog,
        minimize: !spec.dialog,
        maximize: !spec.dialog && spec.resizable,
        show_icon: !spec.dialog,
        caption_color: CAPTION_COLOR.with(|c| c.get()),
        ..Default::default()
    };
    let hwnd = unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let cls = wide(spec.class);
        let title = wide(spec.title);
        CreateWindowExW(
            ex,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            spec.width,
            spec.height,
            spec.owner,
            None,
            Some(inst.into()),
            None,
        )
        .expect("창 생성 실패")
    };
    // 캡션 = OS 캡션 대신 앱이 그림, DWM 다크도 여기서(한 곳)
    let caption = klib_caption::Caption::attach(hwnd.0 as isize, cap_opts);

    // 뷰 영역 = CSS px × DPI 배율, 소유 창 또는 모니터 작업 영역 가운데
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let (w, h) = outer_size(spec.width, spec.height, style, ex, dpi, &cap_opts);
        let area = match spec.owner {
            Some(owner) if IsWindowVisible(owner).as_bool() => {
                let mut r = RECT::default();
                let _ = GetWindowRect(owner, &mut r);
                r
            }
            _ => {
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                mi.rcWork
            }
        };
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.top + (area.bottom - area.top - h) / 2;
        let (x, y) = cascade(x, y, w, h, dpi);
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        if let Some(owner) = spec.owner {
            let _ = EnableWindow(owner, false);
        }
    }

    let view = View::new().expect("KilhoUI View 생성 실패");
    let win = Rc::new(Window {
        hwnd,
        view,
        min_size: Cell::new((spec.min_width, spec.min_height)),
        css: Cell::new((spec.width, spec.height)),
        owner: spec.owner,
        caption,
        cap_opts,
        handler: handler.unwrap_or(Box::new(NoHandler)),
    });
    // USERDATA 가 참조 하나를 쥔다, WM_NCDESTROY 에서 돌려준다
    let raw = Rc::into_raw(win.clone());
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
    }
    WINDOWS.with(|w| w.borrow_mut().insert(hwnd.0 as isize, win.clone()));
    win
}

/// 같은 자리에 이미 우리 창(다른 프로세스 포함)이 있으면 캡션 높이만큼 계단식으로 비킨 좌표 (D3.19)
unsafe fn cascade(mut x: i32, mut y: i32, w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let mut taken: Vec<(i32, i32)> = Vec::new();
    unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let out = &mut *(lp.0 as *mut Vec<(i32, i32)>);
        let mut cls = [0u16; 32];
        let n = GetClassNameW(h, &mut cls) as usize;
        let name = String::from_utf16_lossy(&cls[..n]);
        if name.starts_with("ZipMania") && IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() {
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_ok() {
                out.push((r.left, r.top));
            }
        }
        true.into()
    }
    let _ = EnumWindows(Some(collect), LPARAM(&mut taken as *mut _ as isize));
    let step = GetSystemMetricsForDpi(SM_CYCAPTION, dpi) + GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut mi);
    let near = |a: i32, b: i32| (a - b).abs() <= 4;
    while taken.iter().any(|&(tx, ty)| near(tx, x) && near(ty, y)) {
        if x + step + w > mi.rcWork.right || y + step + h > mi.rcWork.bottom {
            break;
        }
        x += step;
        y += step;
    }
    (x, y)
}

/// 뷰 크기(CSS px) → 창 바깥 크기(디바이스 px), 프레임 + 우리 캡션
fn outer_size(w: i32, h: i32, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, dpi: u32, opts: &klib_caption::Options) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    klib_caption::outer_size((w as f32 * scale) as i32, (h as f32 * scale) as i32, style.0, ex.0, dpi, opts)
}

impl Window {
    /// View 를 창에 붙이고 캡션 아래 영역으로 맞춘 뒤 표시, wire 가 끝난 뒤에 부른다
    pub fn show(&self) {
        unsafe {
            let _ = self.view.attach(self.hwnd.0 as *mut core::ffi::c_void);
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            self.place_view(rc.right, rc.bottom);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// 창 크기 = 기억한 뷰 CSS 크기 × 지금 DPI, 자리는 그대로, 최대화/최소화 제외
    /// DPI 변경, 해상도 변경, 숨긴 창 보이기 때 (D3.26)
    fn fit(&self) {
        unsafe {
            if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                return;
            }
            let (w, h) = self.css.get();
            let dpi = GetDpiForWindow(self.hwnd);
            let style = WINDOW_STYLE(GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32);
            let (ow, oh) = outer_size(w, h, style, ex, dpi, &self.cap_opts);
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            if wr.right - wr.left != ow || wr.bottom - wr.top != oh {
                let _ = SetWindowPos(self.hwnd, None, 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    /// 사용자가 끌어 바꾼 크기 → 뷰 CSS 크기로 기억
    fn remember_css(&self) {
        unsafe {
            if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                return;
            }
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let s = GetDpiForWindow(self.hwnd) as f32 / 96.0;
            let cy = (rc.bottom - self.caption.height()).max(0);
            self.css.set(((rc.right as f32 / s).round() as i32, (cy as f32 / s).round() as i32));
        }
    }

    /// 뷰 = 클라이언트(cx×cy, 디바이스 px)에서 캡션 아래, 캡션 높이는 DPI 따라 매번 읽음
    fn place_view(&self, cx: i32, cy: i32) {
        let ch = self.caption.height();
        self.view.set_bounds(0, ch, cx, (cy - ch).max(0));
    }

    pub fn set_title(&self, title: &str) {
        let t = wide(title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(t.as_ptr()));
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// 최소화 복원 + 표시 + 앞으로(숨긴 채 만든 창은 여기서 처음 붙는다)
    pub fn focus(&self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            if !IsWindowVisible(self.hwnd).as_bool() {
                self.fit();
                self.show();
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn maximize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
        }
    }

    /// DPI 배율(CSS px → 디바이스 px)
    pub fn scale(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) as f32 / 96.0 }
    }

    /// 뷰 좌표(CSS px) → 화면 좌표(디바이스 px)
    pub fn client_to_screen(&self, x: f32, y: f32) -> (i32, i32) {
        let s = self.scale();
        let mut pt = POINT { x: (x * s) as i32, y: (y * s) as i32 + self.caption.height() };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
        }
        (pt.x, pt.y)
    }

    /// 네이티브 팝업 메뉴(화면 좌표), 고른 항목 id, 닫으면 None, 리스너 안에서 그대로 부른다(모달 루프)
    pub fn popup_menu(&self, x: i32, y: i32, items: &[MenuItem<'_>]) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for it in items {
                if it.id == 0 {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                } else {
                    let flags = if it.enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
                    let text = wide(it.label);
                    let _ = AppendMenuW(menu, flags, it.id as usize, PCWSTR(text.as_ptr()));
                }
            }
            let _ = SetForegroundWindow(self.hwnd);
            let side = if RTL.with(|r| r.get()) { TPM_LAYOUTRTL | TPM_RIGHTALIGN } else { TPM_LEFTALIGN };
            let picked = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | side | TPM_TOPALIGN | TPM_RIGHTBUTTON).0,
                x,
                y,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            let id = picked.0 as u32;
            if id == 0 { None } else { Some(id) }
        }
    }

    /// 클라이언트 크기 변경(CSS px) + 최소 크기 갱신 + 그 모니터 가운데, 폼↔진행 전환용
    pub fn resize_to(&self, w: i32, h: i32) {
        self.css.set((w, h));
        let (mw, mh) = self.min_size.get();
        self.min_size.set((mw.min(w), mh.min(h)));
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd);
            let style = WINDOW_STYLE(GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32);
            let (ww, wh) = outer_size(w, h, style, ex, dpi, &self.cap_opts);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let wa = mi.rcWork;
            let x = wa.left + (wa.right - wa.left - ww) / 2;
            let y = wa.top + (wa.bottom - wa.top - wh) / 2;
            let _ = SetWindowPos(self.hwnd, None, x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// 뷰에 왼쪽 버튼 뗌을 넣는다, 모달 루프(DoDragDrop)가 실제 WM_LBUTTONUP 을 삼킨 뒤 눌림 상태를 푼다
    pub fn release_mouse(&self) {
        unsafe {
            let cls = wide("KilhoUIView");
            let Ok(child) = FindWindowExW(Some(self.hwnd), None, PCWSTR(cls.as_ptr()), PCWSTR::null()) else { return };
            if child.0.is_null() {
                return;
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(child, &mut pt);
            let lp = LPARAM(((pt.y as i32 & 0xFFFF) << 16 | (pt.x as i32 & 0xFFFF)) as isize);
            let _ = PostMessageW(Some(child), WM_LBUTTONUP, WPARAM(0), lp);
        }
    }

    /// 탐색기 파일 드롭 받기, Handler::files_dropped 로 온다
    pub fn accept_files(&self) {
        unsafe {
            DragAcceptFiles(self.hwnd, true);
        }
    }

    /// 창 사각형(화면 좌표)
    pub fn rect(&self) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
        }
        rc
    }
}

/// 창 타이머(ms 간격), Handler::timer 로 온다, 같은 id 는 다시 걸면 교체
pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    unsafe {
        let _ = SetTimer(Some(hwnd), id, ms, None);
    }
}

/// 창 타이머 떼기
pub fn kill_timer(hwnd: HWND, id: usize) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}

/// 사용자 메시지(WM_APP 이상)를 창 앞으로, 어느 스레드에서든, Handler::user 로 온다
pub fn post_message(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// 창 하나, 없으면 None, 목록 빌림은 조회 순간뿐
pub fn get(hwnd: HWND) -> Option<Rc<Window>> {
    WINDOWS.with(|w| w.borrow().get(&(hwnd.0 as isize)).cloned())
}

/// 살아 있는 창 전부(스냅샷)
pub fn all() -> Vec<Rc<Window>> {
    WINDOWS.with(|w| w.borrow().values().cloned().collect())
}

/// 주 모니터 작업 영역 크기(CSS px), 저장된 창 크기 clamp 용
pub fn primary_work_area() -> (i32, i32) {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mon = MonitorFromWindow(HWND::default(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(mon, &mut mi);
        let dpi = GetDpiForSystem();
        let s = dpi as f32 / 96.0;
        let wa = mi.rcWork;
        (((wa.right - wa.left) as f32 / s) as i32, ((wa.bottom - wa.top) as f32 / s) as i32)
    }
}

/// 설정 저장 → 모든 창에 통지
pub fn broadcast_settings(s: &Settings) {
    crate::priority::set_enabled(s.low_priority);
    for w in all() {
        w.handler.settings_changed(&w, s);
    }
}

/// 메시지 루프, 보이는 창이 하나도 남지 않을 때까지
pub fn run() {
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    WINDOWS.with(|w| w.borrow_mut().clear());
}

/// 중첩 메시지 루프, done 이 참이 될 때까지(메시지 하나마다 확인), WM_QUIT 은 다시 넣고 빠진다
/// 드래그 소스 콜백처럼 돌아가기 전에 창 작업을 끝내야 하는 자리용 (D3.15)
pub fn pump_until(done: impl Fn() -> bool) {
    unsafe {
        let mut msg = MSG::default();
        while !done() {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 == 0 {
                PostQuitMessage(msg.wParam.0 as i32);
                return;
            }
            if r.0 == -1 {
                return;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// GWLP_USERDATA 의 Rc, 참조 수를 하나 늘려 돌려준다(목록 RefCell 을 빌리지 않음)
unsafe fn window_of(hwnd: HWND) -> Option<Rc<Window>> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window;
    if p.is_null() {
        return None;
    }
    Rc::increment_strong_count(p);
    Some(Rc::from_raw(p))
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            if let Some(w) = window_of(hwnd) {
                let (cx, cy) = ((lp.0 & 0xFFFF) as i32, ((lp.0 >> 16) & 0xFFFF) as i32);
                w.place_view(cx, cy);
                let cy = (cy - w.caption.height()).max(0);
                // 최소화(SIZE_MINIMIZED)는 사용자 크기가 아니다
                if wp.0 as u32 != SIZE_MINIMIZED {
                    let s = GetDpiForWindow(hwnd) as f32 / 96.0;
                    let maximized = wp.0 as u32 == SIZE_MAXIMIZED;
                    w.handler.sized(&w, (cx as f32 / s).round() as i32, (cy as f32 / s).round() as i32, maximized);
                }
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if let Some(w) = window_of(hwnd) {
                let (mw, mh) = w.min_size.get();
                if mw > 0 || mh > 0 {
                    let dpi = GetDpiForWindow(hwnd);
                    let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
                    let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
                    let (ow, oh) = outer_size(mw, mh, style, ex, dpi, &w.cap_opts);
                    let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.x = ow;
                    mmi.ptMinTrackSize.y = oh;
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wp.0 & 0xFFFF) != 0;
            if let Some(w) = window_of(hwnd) {
                w.handler.activate(&w, active);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let rc = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            // 제안 사각형은 자리만, 크기는 기억한 CSS 크기에서 다시 (D3.26)
            if let Some(w) = window_of(hwnd) {
                w.fit();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(w) = window_of(hwnd) {
                w.fit();
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            if let Some(w) = window_of(hwnd) {
                w.remember_css();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if let Some(w) = window_of(hwnd) {
                w.handler.timer(&w, wp.0);
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            // 키보드는 뷰(자식 창)가 받는다, 창이 포커스를 받으면 뷰로 넘긴다
            if let Some(w) = window_of(hwnd) {
                w.view.take_focus();
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wp.0 as *mut _);
            let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let mut paths = Vec::with_capacity(n as usize);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None);
                let mut buf = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                paths.push(String::from_utf16_lossy(&buf[..got as usize]));
            }
            DragFinish(hdrop);
            if let Some(w) = window_of(hwnd) {
                w.handler.files_dropped(&w, paths);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let allow = window_of(hwnd).map(|w| w.handler.close(&w)).unwrap_or(true);
            if allow {
                // owner 복구 = 파괴(숨김) 전, 꺼진 owner 면 Windows 가 다른 프로그램을 활성화 (D3.19)
                if let Some(owner) = window_of(hwnd).and_then(|w| w.owner).filter(|o| IsWindow(Some(*o)).as_bool()) {
                    let _ = EnableWindow(owner, true);
                    let _ = SetForegroundWindow(owner);
                }
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(w) = window_of(hwnd) {
                // owner 복구가 destroyed 보다 먼저 = destroyed 가 같은 owner 로 새 창을 열면 다시 비활성
                if let Some(owner) = w.owner.filter(|o| IsWindow(Some(*o)).as_bool()) {
                    let _ = EnableWindow(owner, true);
                    let _ = SetForegroundWindow(owner);
                }
                w.handler.destroyed(&w);
            }
            // 보이는 창이 이 창뿐이었으면 종료(destroyed 가 새 창을 열었으면 그 창이 남는다)
            let others = all().into_iter().any(|w| w.hwnd != hwnd && IsWindowVisible(w.hwnd).as_bool());
            if !others {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let p = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *const Window;
            if !p.is_null() {
                drop(Rc::from_raw(p));
            }
            let win = WINDOWS.with(|w| w.borrow_mut().remove(&(hwnd.0 as isize)));
            drop(win);
            LRESULT(0)
        }
        m if m >= WM_APP => {
            if let Some(w) = window_of(hwnd) {
                w.handler.user(&w, m, wp, lp);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
