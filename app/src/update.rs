//! 업데이트 확인(앱 시작 1회), 로직은 klib_update, klib_dialog, 여기는 시점, 부모 창, 동의 후 동작만
//! 자동 교체 아님
//! 시작 → 서버 조회 → 다이얼로그 → 예: 브라우저 + 종료 / 아니오: 없음 / notify: 네이티브 알림 바

// 이식 중 미호출(메인 창 이식 뒤 spawn 연결), 완료 시 제거

/// 조회 주소, 저장소 루트 .env 의 UPDATE_URL 을 build.rs 가 박는다, 앱마다 다름
const UPDATE_URL: &str = env!("UPDATE_URL");

/// 백그라운드 업데이트 확인(실패는 무시), 스레드 생성 + 다이얼로그도 그 스레드에서, main = 메인 창 HWND
pub fn spawn(main: Option<isize>) {
    std::thread::spawn(move || {
        let lang = language();
        let mut cfg = klib_update::UpdateConfig::new(UPDATE_URL, version());
        cfg.language = lang.clone();
        cfg.debug = cfg!(debug_assertions);

        // 오프라인의 network 오류는 정상, 앱 실행 무방해
        let info = match klib_update::check(&cfg) {
            Ok(info) => info,
            Err(e) => {
                eprintln!("[update] {e}");
                return;
            }
        };
        if let Some(err) = &info.server_error {
            eprintln!("[update] 서버 응답: {err}");
        }

        // 공지는 다이얼로그 없이 메인 창 아래 알림 바로 띄운다(델파이 TKUpdateBar 와 같은 자리).
        // 창이 아직 안 떴어도 그냥 부른다 — 바가 소유 창이라 호스트가 뜨는 순간 함께 뜬다.
        if let Some(url) = info.notify.as_deref() {
            if let Some(parent) = main {
                let bar = klib_dialog::Bar {
                    text: klib_update::text::notify(&lang),
                    url,
                    parent,
                };
                if let Err(e) = klib_dialog::show_bar(&bar) {
                    eprintln!("[update] 알림 바 실패: {e}");
                }
            }
        }

        let Some(update_url) = info.update.clone() else {
            return;
        };

        let Some(answer) = ask(main, &info, &lang) else {
            return;
        };

        // 다시 보지 않기 = 예/아니오와 무관하게 전송(델파이도 동일)
        if answer.checked {
            let _ = klib_update::send_command(&cfg, "hold");
        }

        if answer.yes {
            let _ = open_url(&update_url);
            // 브라우저로 넘겼으니 앱은 끝, 다른 스레드라 process::exit
            std::process::exit(0);
        }
    });
}

/// 서버에 보낼 버전 문자열, 서버는 문자열 동일 여부만 확인, ZIPMANIA_UPDATE_VERSION 으로 덮어쓰기 가능
/// 서버 목록이 4자리라 semver 3자리에 .0 을 붙인다, 오류 보고도 같은 규칙
fn version() -> String {
    let raw = std::env::var("ZIPMANIA_UPDATE_VERSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());

    format!("{raw}.0")
}

/// 다이얼로그를 띄운다, 띄우지 못하면 None
fn ask(
    main: Option<isize>,
    info: &klib_update::UpdateInfo,
    lang: &str,
) -> Option<klib_dialog::Answer> {
    let text = klib_update::text::dialog(lang);

    let mut dialog = klib_dialog::Dialog {
        title: zipmania_i18n::text("app.name", lang),
        instruction: text.instruction,
        content: text.content,
        icon: klib_dialog::Icon::Warning,
        buttons: klib_dialog::Buttons::YesNo,
        parent: main.filter(|&h| visible(h)),
        stay_on_top: info.stay_on_top,
        ..Default::default()
    };

    // 서버가 style 을 지정했을 때만 요소를 붙인다, 빈 확인란, 빈 링크 금지
    match info.style {
        klib_update::DialogStyle::Hold => dialog.verification = info.text.as_deref(),
        klib_update::DialogStyle::Note => {
            if let (Some(t), Some(u)) = (info.text.as_deref(), info.url.as_deref()) {
                dialog.footer_link = Some((t, u));
            }
        }
        klib_update::DialogStyle::None => {}
    }

    match klib_dialog::show(&dialog) {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("[update] 다이얼로그 실패: {e}");
            None
        }
    }
}

/// 메인 창이 보일 때만 다이얼로그 부모, 숨은 창을 부모로 주면 다이얼로그가 안 보인다(알림 바는 숨은 창에도 붙여 둠)
fn visible(hwnd: isize) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        return unsafe { IsWindowVisible(HWND(hwnd as *mut _)) }.as_bool();
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// 안내 문구 언어 코드, 설정 언어 또는 OS 언어, 앱 UI 언어에 맞추기 금지 — klib_update::text 는 9개 언어(U)
pub fn language() -> String {
    language_from(&crate::settings::load().language)
}

/// --lang 강제 언어, 이번 실행만(설정 미저장) (U7)
static LANG_OVERRIDE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// argv 의 --lang <코드> 제거 + 강제 언어 등록
pub fn take_lang_switch(argv: &mut Vec<String>) {
    if let Some(code) = split_lang(argv) {
        *LANG_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
    }
}

/// argv 에서 --lang <코드> 제거 → 마지막 코드, 값 없는 --lang 은 제거만
fn split_lang(argv: &mut Vec<String>) -> Option<String> {
    let mut code = None;
    while let Some(i) = argv.iter().position(|a| a.eq_ignore_ascii_case("--lang")) {
        let value = argv.get(i + 1).filter(|v| !v.starts_with('-')).cloned();
        argv.drain(i..i + 1 + value.is_some() as usize);
        if let Some(c) = value.map(|v| normalize(&v)).filter(|c| !c.is_empty()) {
            code = Some(c);
        }
    }
    code
}

/// 강제 언어 해제, 환경설정에서 언어를 고른 순간
pub fn clear_lang_override() {
    *LANG_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 언어 코드 두 자리 소문자, ko-KR → ko
fn normalize(raw: &str) -> String {
    raw.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase()
}

/// 설정값(system/ko/en) → 언어 코드, --lang 강제 언어 우선, 설치/제거 훅에서도 사용
pub fn language_from(configured: &str) -> String {
    if let Some(code) = LANG_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return code;
    }
    let configured = configured.to_string();
    let raw = if configured == "system" || configured.is_empty() {
        os_language()
    } else {
        configured
    };
    // 델파이는 ko 처럼 두 자리 전송, ko-KR 에서 앞부분만 사용
    normalize(&raw)
}

#[cfg(windows)]
fn os_language() -> String {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if len <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(len - 1) as usize])
}

#[cfg(not(windows))]
fn os_language() -> String {
    std::env::var("LANG").unwrap_or_default()
}

/// 기본 브라우저로 주소를 연다(델파이 NewIE)
fn open_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("\"{url}\""))
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("미지원".into())
    }
}

#[cfg(test)]
mod tests {
    use super::split_lang;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lang_스위치는_경로로_남지_않는다() {
        let mut a = argv(&["z.exe", "--lang", "JA-jp", r"D:\a.zip"]);
        assert_eq!(split_lang(&mut a).as_deref(), Some("ja"));
        assert_eq!(a, argv(&["z.exe", r"D:\a.zip"]));

        let mut a = argv(&["z.exe", "x", r"D:\a.zip", "--LANG", "en"]);
        assert_eq!(split_lang(&mut a).as_deref(), Some("en"));
        assert_eq!(a, argv(&["z.exe", "x", r"D:\a.zip"]));
    }

    #[test]
    fn 값_없는_lang_은_무시한다() {
        let mut a = argv(&["z.exe", "--lang"]);
        assert_eq!(split_lang(&mut a), None);
        assert_eq!(a, argv(&["z.exe"]));

        let mut a = argv(&["z.exe", "--lang", "--open", "a.zip"]);
        assert_eq!(split_lang(&mut a), None);
        assert_eq!(a, argv(&["z.exe", "--open", "a.zip"]));
    }
}
