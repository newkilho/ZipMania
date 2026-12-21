//! 환경설정 창, 좌측 카테고리 + 우측 콘텐츠 + [초기화]/[닫기], 바꾸는 즉시 저장 + 전 창 통지
//! 값의 정본은 ZipMania.toml, 저장 직전에 파일을 다시 읽어 이 창이 편집하지 않는 필드를 보존

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use kilhoui::Document;
use klib_dom as dom;
use crate::wnd::HWND;

use crate::file_assoc::{self, DEFAULT_ASSOC_EXTS};
use crate::settings::{self, Settings};
use crate::update::language_from;
use crate::wnd::Window;
use crate::{ui, wnd};

const CLASS: &str = "ZipManiaSettings";
const WIDTH: i32 = 780;
const HEIGHT: i32 = 560;
/// 선택 창 복귀 뒤 지연 재읽기 타이머
const TIMER_ASSOC_RECHECK: usize = 1;

struct State {
    hwnd: HWND,
    lang: String,
    theme: String,
    language: String,
    double_click: String,
    extract_create_subfolder: bool,
    extract_delete_after: bool,
    extract_auto_close: bool,
    extract_open_folder: bool,
    low_priority: bool,
    shell_integration: bool,
    shell_menu_cascade: bool,
    file_assoc: HashSet<String>,
    file_assoc_initialized: bool,
    owners: HashMap<String, String>,
    broken: HashSet<String>,
    picking: Option<String>,
    picker_opened: bool,
    selected: String,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static OPEN: RefCell<Option<HWND>> = const { RefCell::new(None) };
}

/// 열기, 이미 열려 있으면 앞으로
pub fn open(owner: Option<HWND>) -> HWND {
    if let Some(h) = OPEN.with(|o| *o.borrow()) {
        if let Some(w) = wnd::get(h) {
            w.focus();
        }
        return h;
    }
    let s = settings::load();
    let lang = language_from(&s.language);
    let mut st = State {
        hwnd: HWND::default(),
        lang: lang.clone(),
        theme: String::new(),
        language: String::new(),
        double_click: String::new(),
        extract_create_subfolder: true,
        extract_delete_after: false,
        extract_auto_close: false,
        extract_open_folder: false,
        low_priority: false,
        shell_integration: false,
        shell_menu_cascade: false,
        file_assoc: HashSet::new(),
        file_assoc_initialized: false,
        owners: HashMap::new(),
        broken: HashSet::new(),
        picking: None,
        picker_opened: false,
        selected: "general".into(),
    };
    apply_settings(&mut st, &s);
    let shared: Shared = Rc::new(RefCell::new(st));

    let title = zipmania_i18n::text("settings.title", &lang).to_string();
    let win = wnd::create(
        &wnd::Spec {
            class: CLASS,
            title: &title,
            width: WIDTH,
            height: HEIGHT,
            min_width: 620,
            min_height: 460,
            resizable: true,
            dialog: true,
            owner,
        },
        Some(Box::new(Handler { state: shared.clone() })),
    );
    let hwnd = win.hwnd;
    shared.borrow_mut().hwnd = hwnd;
    OPEN.with(|o| *o.borrow_mut() = Some(hwnd));
    let _ = win.view.document().set_image("app-icon.png", include_bytes!("../../icons/128x128.png"));

    render(&win, &shared);
    win.show();
    refresh_assoc_status(&shared);
    hwnd
}

struct Handler {
    state: Shared,
}

impl wnd::Handler for Handler {
    /// 선택 창에서 돌아왔을 때 뒷정리 + 결과 재읽기, 선택 창의 종료 시점은 알 수 없다
    fn activate(&self, win: &Window, active: bool) {
        let opened = {
            let mut s = self.state.borrow_mut();
            let o = active && s.picker_opened;
            if o {
                s.picker_opened = false;
            }
            o
        };
        if opened {
            crate::assoc_picker::finish();
            refresh_assoc_status(&self.state);
            wnd::set_timer(win.hwnd, TIMER_ASSOC_RECHECK, 1500);
        }
    }

    fn timer(&self, win: &Window, id: usize) {
        if id == TIMER_ASSOC_RECHECK {
            wnd::kill_timer(win.hwnd, TIMER_ASSOC_RECHECK);
            refresh_assoc_status(&self.state);
        }
    }

    fn destroyed(&self, _win: &Window) {
        OPEN.with(|o| *o.borrow_mut() = None);
    }

    /// 다른 창이 바꾼 설정(지금은 없음), 테마만 따라간다
    fn settings_changed(&self, win: &Window, s: &Settings) {
        let theme = self.state.borrow().theme.clone();
        if theme != s.theme {
            self.state.borrow_mut().theme = s.theme.clone();
            ui::apply_theme(&win.view, &ui::SETTINGS, ui::theme(&s.theme));
        }
        // 압축 창에서도 바뀐다, 옛 값으로 되저장 금지
        self.state.borrow_mut().low_priority = s.low_priority;
        dom::set_checked(win.view.document(), "low-priority", s.low_priority);
    }
}

fn apply_settings(st: &mut State, s: &Settings) {
    st.theme = s.theme.clone();
    st.language = s.language.clone();
    // 모르는 값 = 열기
    st.double_click = if s.double_click == "extract" { "extract" } else { "open" }.into();
    st.extract_create_subfolder = s.extract_create_subfolder;
    st.extract_delete_after = s.extract_delete_after;
    st.extract_auto_close = s.extract_auto_close;
    st.extract_open_folder = s.extract_open_folder;
    st.low_priority = s.low_priority;
    st.shell_integration = s.shell_integration;
    st.shell_menu_cascade = s.shell_menu_cascade;
    // 저장 값에 목록 밖 확장자가 섞여도 화면에는 아는 것만
    st.file_assoc = s
        .file_assoc
        .iter()
        .filter(|e| DEFAULT_ASSOC_EXTS.contains(&e.as_str()))
        .cloned()
        .collect();
    st.file_assoc_initialized = s.file_assoc_initialized;
}

/// 정보 페이지의 오픈소스 고지 원문
const NOTICES: &str = include_str!("../../../THIRD-PARTY-NOTICES.txt");
const HOMEPAGE: &str = "https://kilho.net";

/// HTML 의 동적 자리 채우기: 언어 목록, 확장자 행, 버전, 고지
fn html(st: &State) -> String {
    let mut langs = String::new();
    for (code, label) in zipmania_i18n::LANGS.iter().zip(zipmania_i18n::LANG_LABELS.iter()) {
        langs.push_str(&format!("<option value=\"{code}\">{label}</option>\n"));
    }
    let mut rows = String::new();
    for ext in DEFAULT_ASSOC_EXTS {
        rows.push_str(&format!(
            "<div class=\"ext-row\"><label class=\"check ext\"><input type=\"checkbox\" data-ext=\"{ext}\"> <span class=\"name\">.{ext}</span></label><button class=\"tag\" hidden data-ext=\"{ext}\"></button></div>\n"
        ));
    }
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let src = ui::platform_blocks(ui::SETTINGS.html)
        .replace("<!--@lang-options-->", &langs)
        .replace("<!--@assoc-rows-->", &rows)
        .replace("<!--@version-->", &format!("{} ({arch})", env!("CARGO_PKG_VERSION")));
    zipmania_i18n::fill(&src, &st.lang).replace("<!--@notices-->", &notices_html())
}

/// 고지 원문 → pre 본문, 탭 → 공백 4칸, HTML 이스케이프
fn notices_html() -> String {
    NOTICES
        .replace("\r\n", "\n")
        .replace('\t', "    ")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 문서 적재 + 값 반영 + 리스너, 언어가 바뀌면 통째로 다시
fn render(win: &Window, shared: &Shared) {
    let (src, theme, title) = {
        let st = shared.borrow();
        (html(&st), ui::theme(&st.theme), t(&st, "settings.title").to_string())
    };
    win.set_title(&title);
    let _ = win.view.load_html(&src);
    ui::apply_dir(&win.view, &shared.borrow().lang);
    ui::apply_theme(&win.view, &ui::SETTINGS, theme);
    let doc = win.view.document();
    sync_dom(&doc, &shared.borrow());
    wire(doc, shared);
}

/// 창을 찾아 다시 그린다, 언어가 바뀌었을 때
fn rerender(shared: &Shared) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        render(&w, shared);
    }
}

fn t(st: &State, key: &'static str) -> &'static str {
    zipmania_i18n::text(key, &st.lang)
}

/// 우클릭 메뉴 선택 값, 평면/계단 = 레거시 메뉴(IContextMenu)만 (D3.23)
fn shell_menu_value(on: bool, cascade: bool) -> &'static str {
    match (on, cascade) {
        (false, _) => "off",
        (true, false) => "flat",
        (true, true) => "cascade",
    }
}

/// 선택 값 → (사용, 계단형), 사용 안 함 = 모양은 이전 값 유지
fn parse_shell_menu(value: &str, cascade: bool) -> (bool, bool) {
    match value {
        "off" => (false, cascade),
        v => (true, v == "cascade"),
    }
}

/// 상태 → DOM(체크, 선택, 뱃지, 안내), 값이 바뀔 때마다
fn sync_dom(doc: &Document<'_>, st: &State) {
    if let Some(sel) = doc.get_element_by_id("double-click") {
        let _ = sel.set_value(&st.double_click);
    }
    dom::set_checked(*doc, "x-subfolder", st.extract_create_subfolder);
    dom::set_checked(*doc, "x-delete", st.extract_delete_after);
    dom::set_checked(*doc, "x-open", st.extract_open_folder);
    dom::set_checked(*doc, "x-close", st.extract_auto_close);
    dom::set_checked(*doc, "low-priority", st.low_priority);
    if let Some(sel) = doc.get_element_by_id("shell-menu") {
        let _ = sel.set_value(shell_menu_value(st.shell_integration, st.shell_menu_cascade));
    }
    dom::set_checked(*doc, "assoc-all", st.file_assoc.len() == DEFAULT_ASSOC_EXTS.len());
    if let Some(sel) = doc.get_element_by_id("language") {
        let _ = sel.set_value(&st.language);
    }
    if let Some(sel) = doc.get_element_by_id("theme") {
        let _ = sel.set_value(&st.theme);
    }
    let mut blocked = 0;
    if let Some(grid) = doc.get_element_by_id("ext-grid") {
        for row in grid.children() {
            let Some(input) = row.query_selector("input") else { continue };
            let ext = input.attribute("data-ext").unwrap_or_default();
            let on = st.file_assoc.contains(&ext);
            input.set_checked(on);
            let Some(tag) = row.query_selector(".tag") else { continue };
            let other = st.owners.get(&ext);
            let show = on && (other.is_some() || st.broken.contains(&ext));
            dom::show_el(tag, show);
            if show {
                if on && other.is_some() {
                    blocked += 1;
                }
                let hint = match other {
                    // 빈 이름 = 버려진 지정, Windows 가 앱을 묻는 상태(stale)
                    Some(app) if app.is_empty() => t(st, "settings.assocStaleHint").to_string(),
                    Some(app) => t(st, "settings.assocPickerHint").replace("{app}", app),
                    None => t(st, "settings.assocBrokenHint").to_string(),
                };
                let _ = tag.set_attribute("title", &hint);
                let working = st.picking.as_deref() == Some(ext.as_str());
                let _ = tag.set_text_content(t(
                    st,
                    if working { "settings.assocPickerWorking" } else { "settings.assocPickerForce" },
                ));
                tag.set_disabled(st.picking.is_some());
            }
        }
    }
    // 체크했는데 아무 일도 안 일어나는 확장자가 있을 때만 그 사실을 알린다
    if let Some(note) = doc.get_element_by_id("assoc-blocked") {
        dom::show_el(note, blocked != 0);
        let _ = note.set_text_content(
            &t(st, "settings.assocBlockedNote").replace("{count}", &blocked.to_string()),
        );
    }
    if let Some(b) = doc.get_element_by_id("btn-defaults") {
        b.class_list().set("primary", blocked > 0);
    }
    show_pane(doc, &st.selected);
}

fn show_pane(doc: &Document<'_>, id: &str) {
    if let Some(cats) = doc.get_element_by_id("cats") {
        for b in cats.children() {
            let mine = b.attribute("data-cat").as_deref() == Some(id);
            b.class_list().set("on", mine);
            if mine {
                if let Some(title) = doc.get_element_by_id("pane-title") {
                    let _ = title.set_text_content(&b.text_content());
                }
            }
        }
    }
    for p in doc.query_selector_all(".pane") {
        let mine = p.attribute("data-pane").as_deref() == Some(id);
        dom::show_el(p, mine);
    }
}

fn set_error(doc: &Document<'_>, msg: &str) {
    if let Some(e) = doc.get_element_by_id("error") {
        let _ = e.set_text_content(msg);
        dom::show_el(e, !msg.is_empty());
    }
}

/// 현재 값 저장 + 전 창 통지, 저장 직전 파일 재읽기 후 병합(미편집 필드 보호)
fn persist(doc: &Document<'_>, shared: &Shared) {
    let (settings, err) = {
        let st = shared.borrow();
        let (mut s, trusted) = settings::load_checked();
        if !trusted {
            (s, Some("ZipMania.toml 을 읽지 못해 저장하지 않았습니다".to_string()))
        } else {
            s.theme = st.theme.clone();
            s.language = st.language.clone();
            s.double_click = st.double_click.clone();
            s.extract_create_subfolder = st.extract_create_subfolder;
            s.extract_delete_after = st.extract_delete_after;
            s.extract_auto_close = st.extract_auto_close;
            s.extract_open_folder = st.extract_open_folder;
            s.low_priority = st.low_priority;
            s.shell_integration = st.shell_integration;
            s.shell_menu_cascade = st.shell_menu_cascade;
            // 순서를 목록 순으로 고정, 집합 순서로 파일이 매번 달라 보이는 것 방지
            s.file_assoc = DEFAULT_ASSOC_EXTS
                .iter()
                .filter(|e| st.file_assoc.contains(**e))
                .map(|e| e.to_string())
                .collect();
            s.file_assoc_initialized = st.file_assoc_initialized;
            let err = settings::save(&s).err();
            (s, err)
        }
    };
    match err {
        Some(e) => set_error(doc, &e),
        None => {
            set_error(doc, "");
            wnd::broadcast_settings(&settings);
        }
    }
}

/// 확장자별로 지금 쥐고 있는 다른 프로그램, 우리를 가리키는데 등록이 없는 것
fn refresh_assoc_status(shared: &Shared) {
    let exts: Vec<String> = DEFAULT_ASSOC_EXTS.iter().map(|s| s.to_string()).collect();
    let list = file_assoc::status(&exts);
    let hwnd = {
        let mut st = shared.borrow_mut();
        st.owners.clear();
        st.broken.clear();
        for s in list {
            if s.stale {
                st.owners.insert(s.ext.clone(), String::new());
            } else if let Some(o) = s.other {
                st.owners.insert(s.ext.clone(), o);
            }
            if s.broken {
                st.broken.insert(s.ext);
            }
        }
        st.hwnd
    };
    if let Some(w) = wnd::get(hwnd) {
        sync_dom(&w.view.document(), &shared.borrow());
    }
}

/// 파일 연결 = 저장 + 레지스트리 반영 + 사용자가 직접 정했다는 표시
fn apply_assoc(doc: &Document<'_>, shared: &Shared) {
    shared.borrow_mut().file_assoc_initialized = true;
    persist(doc, shared);
    let (wanted, lang) = {
        let st = shared.borrow();
        let wanted: Vec<String> = DEFAULT_ASSOC_EXTS
            .iter()
            .filter(|e| st.file_assoc.contains(**e))
            .map(|e| e.to_string())
            .collect();
        (wanted, st.lang.clone())
    };
    if let Err(e) = file_assoc::sync(&wanted, &lang) {
        set_error(doc, &e.to_string());
    }
    refresh_assoc_status(shared);
}

fn sync_shell(doc: &Document<'_>, enabled: bool) {
    crate::shell_reg::sync_all(enabled, &crate::paths::install_root(), &crate::paths::shellext_dll_path(), false);
    let _ = doc;
}

/// Windows 기본 앱 설정(ms-settings:defaultapps), 선택 창의 폴백
/// 홈페이지를 기본 브라우저로
fn open_homepage(doc: &Document<'_>) {
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer").raw_arg(HOMEPAGE).creation_flags(0x0800_0000).spawn()
    };
    #[cfg(not(windows))]
    let r = std::process::Command::new("open").arg(HOMEPAGE).spawn();
    if let Err(e) = r {
        set_error(doc, &e.to_string());
    }
}

/// macOS = 기본 앱은 Finder 정보 가져오기에서 고름, 열 화면 없음 (D3.22)
#[cfg(not(windows))]
fn open_default_apps(_doc: &Document<'_>) {}

#[cfg(windows)]
fn open_default_apps(doc: &Document<'_>) {
    use std::os::windows::process::CommandExt;
    let r = std::process::Command::new("explorer")
        .raw_arg("ms-settings:defaultapps")
        .creation_flags(0x0800_0000)
        .spawn();
    if let Err(e) = r {
        set_error(doc, &e.to_string());
    }
}

/// 뱃지 클릭, 그 확장자의 [기본 앱 선택] 창, 실패하면 기본 앱 설정 전체로 폴백
fn pick_default(doc: &Document<'_>, shared: &Shared, ext: &str) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        if st.picking.is_some() {
            return;
        }
        st.picking = Some(ext.to_string());
        st.hwnd
    };
    sync_dom(doc, &shared.borrow());
    // 앵커 = 이 창 가운데, 숨긴 속성 창을 놓을 좌표
    let anchor = match wnd::get(hwnd) {
        Some(w) => {
            let rc = w.rect();
            ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2)
        }
        None => (0, 0),
    };
    let ok = crate::assoc_picker::show(ext, anchor);
    if ok {
        shared.borrow_mut().picker_opened = true;
    } else {
        open_default_apps(doc);
    }
    shared.borrow_mut().picking = None;
    sync_dom(doc, &shared.borrow());
}

fn wire(doc: Document<'_>, shared: &Shared) {
    // 카테고리
    if let Some(cats) = doc.get_element_by_id("cats") {
        let sh = shared.clone();
        cats.on("click", move |ev| {
            let Some(id) = ev.target().attribute("data-cat") else { return };
            sh.borrow_mut().selected = id.clone();
            show_pane(&doc, &id);
        });
    }
    if let Some(a) = doc.get_element_by_id("homepage") {
        a.on("click", move |_| open_homepage(&doc));
    }
    // 테마, 이벤트를 기다리지 않고 이 창에 먼저 적용
    if let Some(sel) = doc.get_element_by_id("theme") {
        let sh = shared.clone();
        sel.on("change", move |ev| {
            let v = ev.target().value();
            let hwnd = {
                let mut st = sh.borrow_mut();
                st.theme = v.clone();
                st.hwnd
            };
            if let Some(w) = wnd::get(hwnd) {
                ui::apply_theme(&w.view, &ui::SETTINGS, ui::theme(&v));
            }
            sync_dom(&doc, &sh.borrow());
            persist(&doc, &sh);
        });
    }
    // 언어, 문서를 새 언어로 다시 그린다
    if let Some(sel) = doc.get_element_by_id("language") {
        let sh = shared.clone();
        sel.on("change", move |ev| {
            let v = ev.target().value();
            {
                let mut st = sh.borrow_mut();
                st.language = v.clone();
                crate::update::clear_lang_override();
                st.lang = language_from(&v);
            }
            persist(&doc, &sh);
            rerender(&sh);
        });
    }
    // 압축 파일 더블클릭, 실행할 때 읽으므로 레지스트리는 그대로 (D3.41)
    if let Some(sel) = doc.get_element_by_id("double-click") {
        let sh = shared.clone();
        sel.on("change", move |ev| {
            sh.borrow_mut().double_click = ev.target().value();
            persist(&doc, &sh);
        });
    }
    // 해제 기본값
    for (id, field) in [
        ("x-subfolder", 0usize),
        ("x-delete", 1),
        ("x-open", 2),
        ("x-close", 3),
        ("low-priority", 4),
    ] {
        if let Some(cb) = doc.get_element_by_id(id) {
            let sh = shared.clone();
            cb.on("change", move |ev| {
                let on = ev.target().is_checked();
                {
                    let mut st = sh.borrow_mut();
                    match field {
                        0 => st.extract_create_subfolder = on,
                        1 => st.extract_delete_after = on,
                        2 => st.extract_open_folder = on,
                        3 => st.extract_auto_close = on,
                        _ => st.low_priority = on,
                    }
                }
                persist(&doc, &sh);
            });
        }
    }
    // 우클릭 메뉴 = 저장 + 사용 여부가 바뀌면 레지스트리 반영, 모양은 셸 확장 DLL 이 메뉴를 열 때마다 ZipMania.toml 에서 읽음
    if let Some(sel) = doc.get_element_by_id("shell-menu") {
        let sh = shared.clone();
        sel.on("change", move |ev| {
            let (was, on) = {
                let mut st = sh.borrow_mut();
                let was = st.shell_integration;
                (st.shell_integration, st.shell_menu_cascade) = parse_shell_menu(&ev.target().value(), st.shell_menu_cascade);
                (was, st.shell_integration)
            };
            persist(&doc, &sh);
            if was != on {
                sync_shell(&doc, on);
            }
        });
    }
    // 파일 연결
    if let Some(all) = doc.get_element_by_id("assoc-all") {
        let sh = shared.clone();
        all.on("change", move |ev| {
            let on = ev.target().is_checked();
            {
                let mut st = sh.borrow_mut();
                st.file_assoc = if on {
                    DEFAULT_ASSOC_EXTS.iter().map(|s| s.to_string()).collect()
                } else {
                    HashSet::new()
                };
            }
            apply_assoc(&doc, &sh);
        });
    }
    if let Some(grid) = doc.get_element_by_id("ext-grid") {
        let sh = shared.clone();
        grid.on("change", move |ev| {
            let target = ev.target();
            let Some(ext) = target.attribute("data-ext") else { return };
            let on = target.is_checked();
            {
                let mut st = sh.borrow_mut();
                if on {
                    st.file_assoc.insert(ext);
                } else {
                    st.file_assoc.remove(&ext);
                }
            }
            apply_assoc(&doc, &sh);
        });
        let sh = shared.clone();
        grid.on("click", move |ev| {
            let target = ev.target();
            if !target.class_list().contains("tag") {
                return;
            }
            if let Some(ext) = target.attribute("data-ext") {
                pick_default(&doc, &sh, &ext);
            }
        });
    }
    if let Some(b) = doc.get_element_by_id("btn-defaults") {
        b.on("click", move |_| open_default_apps(&doc));
    }
    // 초기화, 모든 설정을 기본값으로 + 레지스트리도 함께 복원
    if let Some(b) = doc.get_element_by_id("btn-reset") {
        let sh = shared.clone();
        b.on("click", move |_| {
            {
                let mut st = sh.borrow_mut();
                let d = Settings::default();
                apply_settings(&mut st, &d);
                st.lang = language_from(&d.language);
            }
            persist(&doc, &sh);
            sync_shell(&doc, false);
            if let Err(e) = file_assoc::sync(&[], &sh.borrow().lang) {
                set_error(&doc, &e.to_string());
            }
            rerender(&sh);
            refresh_assoc_status(&sh);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 우클릭_메뉴_선택은_설정_둘과_맞는다() {
        for (on, cascade, value) in [(true, false, "flat"), (true, true, "cascade"), (false, false, "off"), (false, true, "off")] {
            assert_eq!(shell_menu_value(on, cascade), value);
            assert_eq!(parse_shell_menu(value, cascade), (on, cascade));
        }
        // 화면의 선택지 = 위의 세 값
        let html = include_str!("../../ui/settings.html");
        let sel = html.split("id=\"shell-menu\"").nth(1).unwrap().split("</select>").next().unwrap();
        for v in ["off", "flat", "cascade"] {
            assert!(sel.contains(&format!("value=\"{v}\"")), "{v} 선택지가 없다");
        }
    }
}
