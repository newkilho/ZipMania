//! 창틀, 창 하나 = OS 창 + KilhoUI View, 모든 창이 메인 스레드 하나의 런루프 위 (D3.19, D3.22)
//! OS 호출은 windows.rs / macos.rs 안에만, 화면은 이 모듈의 타입과 함수만 쓴다
//! 공용: Spec, Handler, MenuItem, confirm / OS 갈래: Window, create, get, all, run, set_timer, kill_timer, post_message

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::*;

use crate::settings::Settings;

/// 예/아니오 확인 창(그 창의 모달, 공용 klib_dialog), 예면 true, warning = 경고 아이콘 + 아니오 기본 (D3.23)
pub fn confirm(hwnd: HWND, title: &str, text: &str, warning: bool) -> bool {
    let m = klib_dialog::Message {
        title,
        text,
        icon: if warning { klib_dialog::Icon::Warning } else { klib_dialog::Icon::Question },
        buttons: klib_dialog::Buttons::YesNo,
        default_no: warning,
        parent: (!hwnd.0.is_null()).then_some(hwnd.0 as isize),
        stay_on_top: false,
        foreground: false,
    };
    klib_dialog::message(&m).unwrap_or(false)
}

/// 창 생성 인자, 크기는 CSS px(캡션 아래 뷰 영역)
pub struct Spec<'a> {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub class: &'static str,
    pub title: &'a str,
    pub width: i32,
    pub height: i32,
    pub min_width: i32,
    pub min_height: i32,
    pub resizable: bool,
    pub dialog: bool,
    pub owner: Option<HWND>,
}

/// 창별 사용자 처리, 기본은 아무것도 안 함, 상태는 구현체가 RefCell 로
pub trait Handler {
    /// 창 활성/비활성
    fn activate(&self, _win: &Window, _active: bool) {}
    /// 창이 닫히기 직전(WM_CLOSE), false 면 닫지 않음
    fn close(&self, _win: &Window) -> bool {
        true
    }
    /// WM_APP 이상의 사용자 메시지
    fn user(&self, _win: &Window, _msg: u32, _wp: WPARAM, _lp: LPARAM) {}
    /// set_timer 의 한 틱, id = 타이머 번호
    fn timer(&self, _win: &Window, _id: usize) {}
    /// 창 파괴 직후
    fn destroyed(&self, _win: &Window) {}
    /// 어느 창이든 설정을 저장했을 때(자기 자신 포함)
    fn settings_changed(&self, _win: &Window, _s: &Settings) {}
    /// 탐색기에서 떨어뜨린 파일들(accept_files 를 켠 창만)
    fn files_dropped(&self, _win: &Window, _paths: Vec<String>) {}
    /// 크기 변경(WM_SIZE), w/h = 뷰 CSS px(캡션 제외), maximized = 최대화 상태, 최소화는 오지 않음
    fn sized(&self, _win: &Window, _w: i32, _h: i32, _maximized: bool) {}
}

/// 팝업 메뉴 항목, id 0 = 구분선
pub struct MenuItem<'a> {
    pub id: u32,
    pub label: &'a str,
    pub enabled: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(id: u32, label: &'a str, enabled: bool) -> Self {
        Self { id, label, enabled }
    }
    pub fn sep() -> Self {
        Self { id: 0, label: "", enabled: false }
    }
}

struct NoHandler;
impl Handler for NoHandler {}
