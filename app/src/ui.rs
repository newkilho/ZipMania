//! 화면 자원 조립, 시트 = style.css + 화면.css + skin/<테마>.css + 프리셋 덮어쓰기 한 장, HTML = 조각 끼우기 + {{키}} 치환 (D3.19)
//! 파일은 전부 include_str 로 exe 안, 실행 위치에 기대지 않음

use crate::theme::Preset;
use kilhoui::View;

const STYLE: &str = include_str!("../ui/style.css");
const JOB_CSS: &str = include_str!("../ui/job.css");
const SKIN_LIGHT: &str = include_str!("../../skin/default/light.css");
const SKIN_DARK: &str = include_str!("../../skin/default/dark.css");

/// 공유 조각, <!--@part:이름--> 자리에 들어간다
const PARTS: &[(&str, &str)] = &[("job-view", include_str!("../ui/parts/job-view.html"))];

/// 화면 하나의 HTML/CSS 짝, css 는 순서대로 이어 붙는다
pub struct Screen {
    pub html: &'static str,
    pub css: &'static [&'static str],
}

pub const SETTINGS: Screen = Screen {
    html: include_str!("../ui/settings.html"),
    css: &[include_str!("../ui/settings.css")],
};

pub const COMPRESS: Screen = Screen {
    html: include_str!("../ui/compress.html"),
    css: &[JOB_CSS, include_str!("../ui/compress.css")],
};

pub const EXTRACT: Screen = Screen {
    html: include_str!("../ui/extract.html"),
    css: &[JOB_CSS, include_str!("../ui/extract.css")],
};

pub const DRAGOUT: Screen = Screen {
    html: include_str!("../ui/dragout.html"),
    css: &[JOB_CSS, include_str!("../ui/dragout.css")],
};

pub const MAIN: Screen = Screen {
    html: include_str!("../ui/main.html"),
    css: &[include_str!("../ui/main.css")],
};

/// 설정의 theme 이름 → 프리셋, system = OS 앱 테마
pub fn theme(name: &str) -> &'static Preset {
    crate::theme::preset(name, os_dark_theme())
}

/// OS 앱 테마(HKCU Personalize AppsUseLightTheme), 못 읽으면 라이트
#[cfg(windows)]
pub fn os_dark_theme() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v == 0)
        .unwrap_or(false)
}
#[cfg(not(windows))]
pub fn os_dark_theme() -> bool {
    false
}

/// 시트 한 장, 순서가 우선순위: 구조 → 화면 → 스킨 변수 → 프리셋 덮어쓰기
pub fn stylesheet(screen: &Screen, theme: &Preset) -> String {
    let skin = if theme.dark { SKIN_DARK } else { SKIN_LIGHT };
    let mut s = String::with_capacity(STYLE.len() + skin.len() + 4096);
    s.push_str(STYLE);
    for css in screen.css {
        s.push('\n');
        s.push_str(css);
    }
    s.push('\n');
    s.push_str(skin);
    s.push_str(&crate::theme::overrides(theme));
    s
}

/// 테마 적용, DOM 유지(load_css 는 입력값을 남긴다), data-theme 은 CSS 의 테마 한정 규칙용
pub fn apply_theme(view: &View, screen: &Screen, theme: &Preset) {
    let dark = theme.dark;
    klib_caption::set_theme(dark);
    crate::wnd::set_caption_color(Some(crate::theme::caption(theme)));
    let _ = view.load_css(&stylesheet(screen, theme));
    let doc = view.document();
    doc.set_media(dark, false);
    let _ = doc.root().set_attribute("data-theme", if dark { "dark" } else { "light" });
}

/// 오른쪽→왼쪽 언어
pub fn is_rtl(lang: &str) -> bool {
    matches!(lang, "ar" | "he" | "fa" | "ur")
}

/// 글 방향 = 문서 루트 dir + 캡션/팝업 메뉴(앱 전체), load_html 직후
pub fn apply_dir(view: &View, lang: &str) {
    let rtl = is_rtl(lang);
    let _ = view.document().root().set_attribute("dir", if rtl { "rtl" } else { "ltr" });
    crate::wnd::set_rtl(rtl);
}

/// 이 문서가 오른쪽→왼쪽인가(apply_dir 가 단 루트 dir), 마우스 좌표 계산용
pub fn doc_rtl(doc: &kilhoui::Document<'_>) -> bool {
    doc.root().attribute("dir").as_deref() == Some("rtl")
}

/// 화면 HTML 조립: 화면의 <!--@slot 이름--> … <!--@endslot--> 을 떼어 조각의 <!--@slot:이름--> 에 넣고
/// <!--@part:이름--> 자리에 조각을 끼운 뒤 {{키}} 를 채운다, 문자열 단계라 DOM 은 하나
pub fn html(screen: &Screen, lang: &str) -> String {
    let mut src = platform_blocks(screen.html);
    let mut slots: Vec<(String, String)> = Vec::new();
    while let Some(i) = src.find("<!--@slot ") {
        let Some(name_end) = src[i..].find("-->") else { break };
        let name = src[i + 10..i + name_end].trim().to_string();
        let body_start = i + name_end + 3;
        let Some(end_rel) = src[body_start..].find("<!--@endslot-->") else { break };
        let body = src[body_start..body_start + end_rel].to_string();
        src.replace_range(i..body_start + end_rel + "<!--@endslot-->".len(), "");
        slots.push((name, body));
    }
    for (name, part) in PARTS {
        let marker = format!("<!--@part:{name}-->");
        if !src.contains(&marker) {
            continue;
        }
        let mut filled = part.to_string();
        for (slot, body) in &slots {
            filled = filled.replace(&format!("<!--@slot:{slot}-->"), body);
        }
        src = src.replace(&marker, &filled);
    }
    zipmania_i18n::fill(&src, lang)
}

/// 화면이 쓰는 이미지 등록, 이름 = CSS/HTML 의 src 문자열 그대로
pub fn register_images(view: &View) {
    let doc = view.document();
    const ICONS: &[(&str, &[u8])] = &[
        ("chevron.svg", include_bytes!("../ui/icons/chevron.svg")),
        ("chevron-down.svg", include_bytes!("../ui/icons/chevron-down.svg")),
        ("tb-open.svg", include_bytes!("../ui/icons/tb-open.svg")),
        ("tb-extract.svg", include_bytes!("../ui/icons/tb-extract.svg")),
        ("tb-new.svg", include_bytes!("../ui/icons/tb-new.svg")),
        ("tb-add.svg", include_bytes!("../ui/icons/tb-add.svg")),
        ("tb-remove.svg", include_bytes!("../ui/icons/tb-remove.svg")),
        ("tb-test.svg", include_bytes!("../ui/icons/tb-test.svg")),
        ("tb-scan.svg", include_bytes!("../ui/icons/tb-scan.svg")),
        ("tb-flat.svg", include_bytes!("../ui/icons/tb-flat.svg")),
        ("tb-settings.svg", include_bytes!("../ui/icons/tb-settings.svg")),
        ("empty-archive.svg", include_bytes!("../ui/icons/empty-archive.svg")),
        ("toolbar-wave.svg", include_bytes!("../ui/icons/toolbar-wave.svg")),
    ];
    for (name, bytes) in ICONS {
        let _ = doc.set_image(name, bytes);
    }
    if let Some(png) = crate::sysicon::icon_png("", true) {
        let _ = doc.set_image("sys-folder.png", &png);
    }
}

/// Windows 전용 블록(<!--@win--> ~ <!--@/win-->), Windows = 표시만 제거, macOS = 블록째 제거(탐색기 메뉴, 파일 연결, 낮은 우선순위) (D3.22)
pub fn platform_blocks(src: &str) -> String {
    const OPEN: &str = "<!--@win-->";
    const CLOSE: &str = "<!--@/win-->";
    if cfg!(windows) {
        return src.replace(OPEN, "").replace(CLOSE, "");
    }
    let mut out = String::new();
    let mut rest = src;
    while let Some(i) = rest.find(OPEN) {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find(CLOSE) {
            Some(j) => &rest[i + j + CLOSE.len()..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 조각과 슬롯이 제자리에 들어가고 표식은 남지 않는다
    #[test]
    fn 조각과_슬롯_조립() {
        let out = html(&EXTRACT, "en");
        assert!(out.contains("id=\"job-view\""), "job-view 조각이 안 들어갔다");
        assert!(out.contains("id=\"after-close\""), "options 슬롯이 비었다");
        assert!(out.contains("id=\"btn-job-close\""), "actions 슬롯이 비었다");
        for marker in ["<!--@part", "<!--@slot", "<!--@endslot", "{{"] {
            assert!(!out.contains(marker), "{marker} 가 남았다");
        }
        // 슬롯 본문은 한 번만(조각 안), 화면 쪽 정의 자리에는 없다
        assert_eq!(out.matches("id=\"after-close\"").count(), 1);
        let c = html(&COMPRESS, "ko");
        assert!(c.contains("id=\"job-view\"") && c.contains("id=\"btn-job-close\""));
        assert!(!c.contains("{{"));
        let m = html(&MAIN, "en");
        assert!(m.contains("id=\"vrows\"") && !m.contains("{{"));
    }

    /// 뷰 시험 직렬화, 엔진 = UI 스레드 하나 전제(병렬이면 레이아웃 값이 섞임)
    static VIEWS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn view_lock() -> std::sync::MutexGuard<'static, ()> {
        VIEWS.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 창 없는 뷰, 라이트 테마, 800x600
    fn view(screen: &Screen) -> View {
        let v = View::new().unwrap();
        v.set_bounds(0, 0, 800, 600);
        v.load_html(&html(screen, "ko")).unwrap();
        v.load_css(&stylesheet(screen, crate::theme::preset("light", false))).unwrap();
        v
    }

    /// 화면에 자리를 차지하는가
    fn seen(e: kilhoui::Element<'_>) -> bool {
        let r = e.bounding_rect();
        r.w > 0.0 && r.h > 0.0
    }

    fn by_id<'v>(v: &'v View, id: &str) -> kilhoui::Element<'v> {
        v.document().get_element_by_id(id).unwrap_or_else(|| panic!("#{id} 없음"))
    }

    /// 화면마다 처음에 보이는 것 / 숨은 것, 숨긴 것을 켜면 보이고 다시 끄면 숨음
    #[test]
    fn 처음_화면() {
        let _g = view_lock();
        let cases: &[(&str, &Screen, &[&str], &[&str], &[&str])] = &[
            (
                "compress",
                &COMPRESS,
                &["form", "rows", "empty", "btn-add-files"],
                &["each-note", "password", "enc-label", "pw-warn", "volume-text", "form-error", "job", "btn-job-cancel", "btn-job-open", "btn-job-close"],
                &["job"],
            ),
            (
                "extract",
                &EXTRACT,
                &["form", "browser", "tree"],
                &["menu", "menu-name", "menu-error", "form-error", "job", "btn-job-cancel", "btn-job-open", "btn-job-close", "ov-password", "pw-error", "ov-conflict"],
                &["job", "ov-password", "ov-conflict"],
            ),
            ("dragout", &DRAGOUT, &["job", "btn-job-cancel"], &["btn-job-close", "ov-password", "pw-error"], &["btn-job-close", "ov-password"]),
            (
                "main",
                &MAIN,
                &["toolbar", "tb-open", "empty"],
                &["alert", "assoc", "workspace", "preview", "preview-img", "preview-msg", "s-name", "s-size", "s-date", "empty-folder", "marquee", "progress", "result", "st-enc", "toast", "pw-overlay", "pw-error", "rep-overlay", "rep-hint", "rep-table"],
                &["workspace", "progress", "pw-overlay", "rep-overlay", "st-enc"],
            ),
            ("settings", &SETTINGS, &["btn-reset"], if cfg!(windows) { &["assoc-blocked", "error"] } else { &["error"] }, &[]),
        ];
        for (name, screen, shown, hidden, toggles) in cases {
            let v = view(screen);
            for id in *shown {
                assert!(seen(by_id(&v, id)), "{name}: #{id} 가 처음에 보여야 함");
            }
            for id in *hidden {
                assert!(!seen(by_id(&v, id)), "{name}: #{id} 가 처음에 숨어야 함");
            }
            for id in *toggles {
                let e = by_id(&v, id);
                klib_dom::show_el(e, true);
                assert!(seen(e), "{name}: #{id} 를 켜도 안 보임");
                klib_dom::show_el(e, false);
                assert!(!seen(e), "{name}: #{id} 를 꺼도 보임");
            }
        }
        // 환경설정 칸, 일반만 보임, 다른 칸을 켜면 보임
        let v = view(&SETTINGS);
        let pane = |p: &str| v.document().query_selector(&format!("[data-pane=\"{p}\"]")).unwrap();
        assert!(seen(pane("general")));
        let hidden: &[&str] = if cfg!(windows) { &["extract", "fileAssoc", "about"] } else { &["extract", "about"] };
        for p in hidden {
            assert!(!seen(pane(p)), "settings: {p} 칸이 처음에 숨어야 함");
        }
        klib_dom::show_el(pane("general"), false);
        klib_dom::show_el(pane("about"), true);
        assert!(!seen(pane("general")) && seen(pane("about")));
    }

    /// 압축 창 설정 칸 요소의 (y, 높이), 입력 목록 행 n 개
    fn compress_layout(n: usize) -> Vec<(String, f32, f32)> {
        let v = view(&COMPRESS);
        let doc = v.document();
        let rows = by_id(&v, "rows");
        klib_dom::show_el(by_id(&v, "empty"), n == 0);
        for i in 0..n {
            let item = doc.create_element("div").unwrap();
            item.set_attribute("class", "item").unwrap();
            let name = doc.create_element("span").unwrap();
            name.set_attribute("class", "c-name").unwrap();
            name.append_child(doc.create_text(&format!("photo_{i:03}.jpg")).unwrap()).unwrap();
            item.append_child(name).unwrap();
            rows.append_child(item).unwrap();
        }
        ["output", "format", "volume", "verify-after", "level", "each-mode", "low-form", "btn-start"]
            .iter()
            .filter(|id| cfg!(windows) || **id != "low-form")
            .map(|id| {
                let r = by_id(&v, id).bounding_rect();
                (id.to_string(), r.y, r.h)
            })
            .collect()
    }

    /// 행이 많아도 설정 칸 높이 유지, 창 안, 위에서 아래로 겹치지 않음
    #[test]
    fn 행이_많아도_압축_설정_칸이_눌리지_않는다() {
        let _g = view_lock();
        let base = compress_layout(0);
        let many = compress_layout(50);
        let mut prev_bottom = 0.0f32;
        for ((id, _, h0), (_, y, h)) in base.iter().zip(&many) {
            assert!((h - h0).abs() < 0.5, "#{id} 높이 {h0} -> {h}");
            assert!(*y + 0.5 >= prev_bottom, "#{id} 가 위 요소와 겹침 (y {y}, 위 끝 {prev_bottom})");
            assert!(y + h <= 600.5, "#{id} 가 창 밖 (y {y}, h {h})");
            prev_bottom = y + h;
        }
    }

    /// 프리셋 바탕색이 실제로 칠해짐(밝은 것, 어두운 것)
    #[test]
    fn 프리셋_색이_화면에_칠해진다() {
        let _g = view_lock();
        for (id, bg) in [("sepia", "f8f1e3"), ("midnight", "0f1626")] {
            let p = crate::theme::preset(id, false);
            let v = View::new().unwrap();
            v.set_bounds(0, 0, 800, 600);
            v.load_html(&html(&SETTINGS, "ko")).unwrap();
            v.load_css(&stylesheet(&SETTINGS, p)).unwrap();
            v.document().set_media(p.dark, false);
            let d = v.dump().to_lowercase();
            assert!(d.contains(bg), "{id}: {}", &d[d.find("## paint").unwrap_or(0)..].chars().take(600).collect::<String>());
        }
    }
}
