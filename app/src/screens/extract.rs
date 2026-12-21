//! 압축 풀기 창, 대상 폴더(인라인 폴더 브라우저), 범위, 하위 폴더, 성공 후 삭제 + 진행/완료(jobview)
//! 흐름은 폼 → 충돌 검사 → (충돌 묻기) → extract → 진행 → 완료, 빠른 해제와 각각 풀기(배치)는 폼 생략
//! 작업 이벤트는 워커가 jobs::post 로 이 창 앞에 쌓고 WM_JOB 로 깨운다

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use kilhoui::{key, Document, Element};
use klib_dom as dom;
use crate::wnd::{HWND, LPARAM, WPARAM};

use crate::jobs::{self, JobEvent, WM_JOB};
use crate::models::{ExtractBatchItem, ExtractContext, QuickAccess};
use crate::screens::jobview::{JobView, Phase};
use crate::settings;
use crate::text::{err_text, missing_log_lines, t, tf};
use crate::update::language_from;
use crate::wnd::Window;
use crate::{fsdir, ops, ui, wnd};

const CLASS: &str = "ZipManiaExtract";
/// 폼/진행 화면 창 크기(CSS px), 진행 화면은 폴더 트리가 없어 훨씬 작다
const FORM_SIZE: (i32, i32) = (760, 600);
const JOB_SIZE: (i32, i32) = (480, 440);
const TIMER_TICK: usize = 1;
const QUICK_MIN: f32 = 120.0;
const TREE_MIN: f32 = 220.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Form,
    Job,
}

/// 폴더 트리의 한 행(평면 목록, depth 로 들여쓰기), children = None 은 아직 안 읽음
#[derive(Debug, Clone)]
struct TreeRow {
    name: String,
    path: String,
    depth: usize,
    has_children: bool,
    expanded: bool,
}

struct State {
    hwnd: HWND,
    lang: String,
    // 컨텍스트
    archive: String,
    selected: Vec<String>,
    dest: String,
    flatten: bool,
    scope_selected: bool,
    create_subfolder: bool,
    delete_after: bool,
    batch: Vec<ExtractBatchItem>,
    batch_index: usize,
    batch_issue: bool,
    auto_mode: bool,
    // 진행
    screen: Screen,
    job: JobView,
    job_id: Option<String>,
    starting: bool,
    finishing: bool,
    centered_once: bool,
    auto_close: bool,
    open_after: bool,
    // 충돌, 암호
    conflicts: Vec<String>,
    conflicts_checked: bool,
    conflict_index: usize,
    decisions: HashMap<String, String>,
    password: String,
    need_password: bool,
    show_conflict: bool,
    // 미뤄 둔 새 요청들, 온 순서대로
    pending: VecDeque<ExtractContext>,
    // 폴더 브라우저
    quick: Vec<QuickAccess>,
    tree: Vec<TreeRow>,
    menu_path: String,
    dragging: bool,
    quick_width: f32,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static OPEN: RefCell<Option<(HWND, Shared)>> = const { RefCell::new(None) };
}

impl State {
    fn new(s: &settings::Settings, lang: &str) -> State {
        State {
            hwnd: HWND::default(),
            lang: lang.to_string(),
            archive: String::new(),
            selected: Vec::new(),
            dest: String::new(),
            flatten: false,
            scope_selected: false,
            create_subfolder: s.extract_create_subfolder,
            delete_after: s.extract_delete_after,
            batch: Vec::new(),
            batch_index: 0,
            batch_issue: false,
            auto_mode: false,
            screen: Screen::Form,
            job: JobView::default(),
            job_id: None,
            starting: false,
            finishing: false,
            centered_once: false,
            auto_close: s.extract_auto_close,
            open_after: s.extract_open_folder,
            conflicts: Vec::new(),
            conflicts_checked: false,
            conflict_index: 0,
            decisions: HashMap::new(),
            password: String::new(),
            need_password: false,
            show_conflict: false,
            pending: VecDeque::new(),
            quick: Vec::new(),
            tree: Vec::new(),
            menu_path: String::new(),
            dragging: false,
            quick_width: 160.0,
        }
    }

    fn busy(&self) -> bool {
        self.starting
            || self.finishing
            || self.screen == Screen::Job && self.job.phase == Phase::Running
            || self.show_conflict
            || self.need_password
    }

    /// 실제 풀 대상 경로(하위 폴더 옵션 반영)
    fn final_dest(&self) -> String {
        if self.create_subfolder && !self.dest.is_empty() {
            join_path(&self.dest, &base_no_ext(&self.archive))
        } else {
            to_os_path(&self.dest)
        }
    }

    fn current_selected(&self) -> Vec<String> {
        if self.scope_selected { self.selected.clone() } else { Vec::new() }
    }

    fn batch_mode(&self) -> bool {
        !self.batch.is_empty()
    }
}

/// 열기, 이미 열려 있으면 그 창에 새 요청(작업 중이면 끝난 뒤)
pub fn open(ctx: ExtractContext, owner: Option<HWND>) -> HWND {
    if let Some((h, shared)) = OPEN.with(|o| o.borrow().clone()) {
        if let Some(w) = wnd::get(h) {
            w.focus();
        }
        request(&shared, ctx);
        return h;
    }
    let s = settings::load();
    let lang = language_from(&s.language);
    let shared: Shared = Rc::new(RefCell::new(State::new(&s, &lang)));
    let title = t("extract.windowTitle", &lang).to_string();
    let win = wnd::create(
        &wnd::Spec {
            class: CLASS,
            title: &title,
            width: FORM_SIZE.0,
            height: FORM_SIZE.1,
            min_width: 560,
            min_height: 420,
            resizable: true,
            dialog: false,
            owner,
        },
        Some(Box::new(Handler { state: shared.clone() })),
    );
    let hwnd = win.hwnd;
    shared.borrow_mut().hwnd = hwnd;
    OPEN.with(|o| *o.borrow_mut() = Some((hwnd, shared.clone())));

    ui::register_images(&win.view);
    render(&win, &shared);
    apply_context(&shared, ctx);
    win.show();
    // 레이아웃은 창에 붙은 뒤에야 크기를 아니 선택 행 스크롤은 그 다음
    scroll_selected_to_top(&win.view.document());
    start_if_auto(&shared);
    hwnd
}

/// 창이 열린 상태의 새 요청, 진행 중이면 미뤄 두고 한가해질 때 가져간다
fn request(shared: &Shared, ctx: ExtractContext) {
    if shared.borrow().busy() {
        shared.borrow_mut().pending.push_back(ctx);
        return;
    }
    restart(shared, ctx);
}

/// 이전 작업의 잔재를 지우고 새 컨텍스트로, 진행 화면이었으면 폼 크기로 복원
fn restart(shared: &Shared, ctx: ExtractContext) {
    let (hwnd, was_job) = {
        let mut st = shared.borrow_mut();
        st.job_id = None;
        st.job.reset();
        st.password.clear();
        st.need_password = false;
        st.show_conflict = false;
        st.conflicts.clear();
        st.conflicts_checked = false;
        st.decisions.clear();
        st.batch.clear();
        st.batch_index = 0;
        st.batch_issue = false;
        st.auto_mode = false;
        st.starting = false;
        let was_job = st.screen == Screen::Job;
        st.screen = Screen::Form;
        (st.hwnd, was_job)
    };
    if let Some(w) = wnd::get(hwnd) {
        if was_job {
            shared.borrow_mut().centered_once = false;
            w.min_size.set((560, 420));
            w.resize_to(FORM_SIZE.0, FORM_SIZE.1);
        }
        apply_context(shared, ctx);
        w.focus();
    }
    start_if_auto(shared);
}

/// 컨텍스트 → 상태, 배치/빠른 해제는 폼을 건너뛴다
fn apply_context(shared: &Shared, ctx: ExtractContext) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        let s = settings::load();
        st.auto_close = s.extract_auto_close;
        st.open_after = s.extract_open_folder;
        st.archive = ctx.archive.clone();
        st.selected = ctx.selected.clone();
        st.flatten = ctx.flatten;
        let mut auto = false;
        if !ctx.batch.is_empty() {
            st.batch = ctx.batch.clone();
            auto = true;
        } else if ctx.auto_start {
            if let Some(d) = &ctx.dest {
                auto = true;
                st.dest = d.clone();
                st.create_subfolder = false;
                st.scope_selected = !st.selected.is_empty();
            }
        }
        if auto {
            st.auto_mode = true;
            st.screen = Screen::Job;
            st.job.phase = Phase::Running;
        } else {
            st.create_subfolder = s.extract_create_subfolder;
            st.delete_after = s.extract_delete_after;
            st.dest = to_os_path(&parent_dir(&st.archive));
            st.scope_selected = !st.selected.is_empty();
        }
        st.hwnd
    };
    if let Some(w) = wnd::get(hwnd) {
        let doc = w.view.document();
        let initial = shared.borrow().dest.clone();
        if shared.borrow().screen == Screen::Form && !shared.borrow().quick.is_empty() {
            reveal_to(&doc, shared, &initial);
        }
        sync_form(&doc, &shared.borrow());
        sync_screen(&w, shared);
    }
}

/// 배치/빠른 해제의 첫 시작
fn start_if_auto(shared: &Shared) {
    let (batch, auto) = {
        let st = shared.borrow();
        (st.batch_mode(), st.auto_mode)
    };
    if batch {
        run_batch_item(shared);
    } else if auto {
        confirm_then_extract(shared);
    }
}

struct Handler {
    state: Shared,
}

impl wnd::Handler for Handler {
    fn user(&self, win: &Window, msg: u32, _wp: WPARAM, _lp: LPARAM) {
        if msg == WM_JOB {
            for ev in jobs::take(win.hwnd.0 as isize) {
                dispatch(&self.state, ev);
            }
        }
    }

    fn timer(&self, win: &Window, id: usize) {
        if id == TIMER_TICK {
            let mut st = self.state.borrow_mut();
            if st.screen == Screen::Job && st.job.phase == Phase::Running {
                st.job.tick(Instant::now());
                let lang = st.lang.clone();
                st.job.render(&win.view.document(), &lang);
            }
        }
    }

    fn destroyed(&self, win: &Window) {
        jobs::discard(win.hwnd.0 as isize);
        jobs::JOBS.retire_session(&(win.hwnd.0 as isize).to_string());
        wnd::kill_timer(win.hwnd, TIMER_TICK);
        OPEN.with(|o| *o.borrow_mut() = None);
    }

    fn settings_changed(&self, win: &Window, s: &settings::Settings) {
        ui::apply_theme(&win.view, &ui::EXTRACT, ui::theme(&s.theme));
    }
}

/// 작업 이벤트, 내 job_id 가 아니면 무시
fn dispatch(shared: &Shared, ev: JobEvent) {
    let mine = |id: &str| shared.borrow().job_id.as_deref() == Some(id);
    match ev {
        JobEvent::Progress(p) => {
            if !mine(&p.job_id) {
                return;
            }
            let hwnd = {
                let mut st = shared.borrow_mut();
                st.job.progress(p.percent, p.done, p.total, Instant::now());
                st.job.current = if p.current_file.is_empty() {
                    String::new()
                } else {
                    format!("{}: {}", t("progress.extracting", &st.lang), p.current_file)
                };
                st.hwnd
            };
            render_job(hwnd, shared);
        }
        JobEvent::Done(d) => {
            if mine(&d.job_id) {
                on_job_finished(shared, &d.status, &d.missing, d.missing_total);
            }
        }
        JobEvent::Error(e) => {
            if mine(&e.job_id) {
                on_job_errored(shared, &e.code, &e.message);
            }
        }
        _ => {}
    }
}

// ── 경로 헬퍼 ─────────────────────────────────────────────

fn to_os_path(p: &str) -> String {
    let win_like = p.len() >= 2 && p.as_bytes()[1] == b':' || p.contains('\\');
    if win_like { p.replace('/', "\\") } else { p.replace('\\', "/") }
}

fn parent_dir(p: &str) -> String {
    match p.rfind(['\\', '/']) {
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}

fn file_name_of(p: &str) -> String {
    match p.rfind(['\\', '/']) {
        Some(i) => p[i + 1..].to_string(),
        None => p.to_string(),
    }
}

/// 아카이브 파일명(확장자 하나 제거), backup.tar.gz → backup.tar
fn base_no_ext(p: &str) -> String {
    let name = file_name_of(p);
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => name,
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    let sep = if dir.len() >= 2 && dir.as_bytes()[1] == b':' || dir.contains('\\') { '\\' } else { '/' };
    let trimmed = dir.trim_end_matches(['\\', '/']);
    to_os_path(&format!("{trimmed}{sep}{name}"))
}

/// 경로 비교용 정규화(구분자 통일 + 끝 슬래시 제거 + 소문자)
fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn is_ancestor(anc: &str, desc: &str) -> bool {
    let a = norm(anc);
    let d = norm(desc);
    if d.is_empty() || a == d {
        return false;
    }
    a.is_empty() || d.starts_with(&format!("{a}/"))
}

// ── 화면 ──────────────────────────────────────────────────

/// 문서 적재 + 폴더 브라우저 채우기 + 리스너
fn render(win: &Window, shared: &Shared) {
    let (src, theme) = {
        let st = shared.borrow();
        (ui::html(&ui::EXTRACT, &st.lang), ui::theme(&settings::load().theme))
    };
    let _ = win.view.load_html(&src);
    ui::apply_dir(&win.view, &shared.borrow().lang);
    ui::apply_theme(&win.view, &ui::EXTRACT, theme);
    let doc = win.view.document();
    load_browser(&doc, shared);
    wire(doc, shared);
}

/// 바로가기와 드라이브 루트, 아이콘은 시스템 것
fn load_browser(doc: &Document<'_>, shared: &Shared) {
    let quick = fsdir::list_quick_access();
    for q in &quick {
        if let Some(png) = &q.icon {
            let _ = doc.set_image(&format!("qicon:{}", q.path), png);
        }
    }
    let roots = fsdir::list_dir_children(None);
    {
        let mut st = shared.borrow_mut();
        st.quick = quick;
        st.tree = roots
            .into_iter()
            .map(|d| TreeRow { name: d.name, path: d.path, depth: 0, has_children: d.has_children, expanded: false })
            .collect();
    }
    render_quick(doc, &shared.borrow());
    render_tree(doc, &shared.borrow());
}

fn render_quick(doc: &Document<'_>, st: &State) {
    let Some(box_) = doc.get_element_by_id("quick") else { return };
    for c in box_.children().collect::<Vec<_>>() {
        c.remove();
    }
    let sel = norm(&st.dest);
    let mut prev_drive = false;
    for (i, q) in st.quick.iter().enumerate() {
        if q.kind == "drive" && i > 0 && !prev_drive {
            if let Ok(sep) = doc.create_element("div") {
                let _ = sep.set_attribute("class", "qsep");
                let _ = box_.append_child(sep);
            }
        }
        prev_drive = q.kind == "drive";
        let Ok(item) = doc.create_element("div") else { continue };
        let _ = item.set_attribute("class", if norm(&q.path) == sel { "qitem active" } else { "qitem" });
        let _ = item.set_attribute("data-path", &q.path);
        let _ = item.set_attribute("title", &q.path);
        if let Ok(img) = doc.create_element("img") {
            let _ = img.set_attribute("class", "qicon");
            let _ = img.set_attribute("src", &if q.icon.is_some() { format!("qicon:{}", q.path) } else { "sys-folder.png".into() });
            let _ = item.append_child(img);
        }
        let label = {
            let key: &'static str = match q.kind.as_str() {
                "desktop" => "folderPicker.desktop",
                "downloads" => "folderPicker.downloads",
                "documents" => "folderPicker.documents",
                "pictures" => "folderPicker.pictures",
                "music" => "folderPicker.music",
                _ => "",
            };
            if key.is_empty() { q.name.clone() } else { t(key, &st.lang).to_string() }
        };
        if let (Ok(span), Ok(text)) = (doc.create_element("span"), doc.create_text(&label)) {
            let _ = span.set_attribute("class", "qname");
            let _ = span.append_child(text);
            let _ = item.append_child(span);
        }
        let _ = box_.append_child(item);
    }
}

/// 트리 전체를 다시 그린다(행이 수백이라 통째 재생성으로 충분)
fn render_tree(doc: &Document<'_>, st: &State) {
    let Some(box_) = doc.get_element_by_id("tree") else { return };
    for c in box_.children().collect::<Vec<_>>() {
        c.remove();
    }
    let sel = norm(&st.dest);
    for (i, row) in st.tree.iter().enumerate() {
        let Ok(node) = doc.create_element("div") else { continue };
        let active = norm(&row.path) == sel;
        let _ = node.set_attribute("class", if active { "dnode active" } else { "dnode" });
        let _ = node.set_attribute("data-index", &i.to_string());
        let _ = node.set_attribute("style", &format!("padding-inline-start:{}px", row.depth * 14 + 6));
        if let Ok(chev) = doc.create_element("span") {
            let cls = if !row.has_children { "chev none" } else if row.expanded { "chev open" } else { "chev" };
            let _ = chev.set_attribute("class", cls);
            let _ = chev.set_attribute("data-chev", "1");
            if let Ok(img) = doc.create_element("img") {
                let _ = img.set_attribute("src", "chevron.svg");
                let _ = chev.append_child(img);
            }
            let _ = node.append_child(chev);
        }
        if let Ok(img) = doc.create_element("img") {
            let _ = img.set_attribute("class", "dicon");
            let _ = img.set_attribute("src", "sys-folder.png");
            let _ = node.append_child(img);
        }
        if let (Ok(span), Ok(text)) = (doc.create_element("span"), doc.create_text(&row.name)) {
            let _ = span.set_attribute("class", "dname");
            let _ = span.set_attribute("dir", "auto");
            let _ = span.set_attribute("title", &row.name);
            let _ = span.append_child(text);
            let _ = node.append_child(span);
        }
        let _ = box_.append_child(node);
    }
}

/// 선택 표시만 갱신(트리를 다시 만들지 않는다, 사용자가 펼쳐 둔 것을 유지)
fn mark_selection(doc: &Document<'_>, st: &State) {
    let sel = norm(&st.dest);
    for n in doc.query_selector_all("#tree .dnode") {
        let idx: usize = n.attribute("data-index").and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
        let on = st.tree.get(idx).map(|r| norm(&r.path) == sel).unwrap_or(false);
        n.class_list().set("active", on);
    }
    for q in doc.query_selector_all("#quick .qitem") {
        let on = q.attribute("data-path").map(|p| norm(&p) == sel).unwrap_or(false);
        q.class_list().set("active", on);
    }
    if let Some(input) = doc.get_element_by_id("dest") {
        let _ = input.set_value(&st.dest);
    }
}

/// i 번째 행 펼치기(하위 폴더 읽어 뒤에 끼움)
fn expand_row(shared: &Shared, i: usize) {
    let (path, already) = {
        let st = shared.borrow();
        let Some(r) = st.tree.get(i) else { return };
        (r.path.clone(), r.expanded || !r.has_children)
    };
    if already {
        return;
    }
    let children = fsdir::list_dir_children(Some(&path));
    let mut st = shared.borrow_mut();
    let depth = st.tree[i].depth + 1;
    st.tree[i].expanded = true;
    let rows: Vec<TreeRow> = children
        .into_iter()
        .map(|d| TreeRow { name: d.name, path: d.path, depth, has_children: d.has_children, expanded: false })
        .collect();
    let at = i + 1;
    st.tree.splice(at..at, rows);
}

/// i 번째 행 접기(그 아래 더 깊은 행 제거)
fn collapse_row(st: &mut State, i: usize) {
    let depth = st.tree[i].depth;
    st.tree[i].expanded = false;
    let mut end = i + 1;
    while end < st.tree.len() && st.tree[end].depth > depth {
        end += 1;
    }
    st.tree.drain(i + 1..end);
}

/// 경로 선택 + 트리를 그 경로까지 전개 + 그 행을 위로
fn reveal_to(doc: &Document<'_>, shared: &Shared, target: &str) {
    shared.borrow_mut().dest = target.to_string();
    // 루트부터 조상을 차례로 펼친다
    let mut i = 0;
    loop {
        let (len, hit) = {
            let st = shared.borrow();
            let hit = st.tree[i..].iter().position(|r| is_ancestor(&r.path, target) || norm(&r.path) == norm(target)).map(|p| p + i);
            (st.tree.len(), hit)
        };
        let Some(j) = hit else { break };
        if norm(&shared.borrow().tree[j].path) == norm(target) {
            break;
        }
        expand_row(shared, j);
        i = j + 1;
        if i >= len && shared.borrow().tree.len() == len {
            break;
        }
    }
    render_tree(doc, &shared.borrow());
    mark_selection(doc, &shared.borrow());
    scroll_selected_to_top(doc);
}

/// 선택 행을 트리 상단으로
fn scroll_selected_to_top(doc: &Document<'_>) {
    if let Some(tree) = doc.get_element_by_id("tree") {
        if let Some(node) = tree.query_selector(".dnode.active") {
            let (_, y) = tree.scroll_offset();
            let top = node.bounding_rect().y - tree.bounding_rect().y;
            tree.scroll_to(0.0, y + top);
        }
    }
}

/// 폼 위젯 ← 상태
fn sync_form(doc: &Document<'_>, st: &State) {
    let el = |id: &str| doc.get_element_by_id(id);
    if let Some(i) = el("dest") {
        let _ = i.set_value(&st.dest);
    }
    let n = st.selected.len();
    if let Some(r) = el("scope-all") {
        r.set_checked(!st.scope_selected);
    }
    if let Some(r) = el("scope-sel") {
        r.set_checked(st.scope_selected);
        r.set_disabled(n == 0);
    }
    if let Some(l) = el("scope-sel-label") {
        l.class_list().set("disabled", n == 0);
    }
    if let Some(s) = el("scope-sel-text") {
        let mut text = t("extract.scopeSelected", &st.lang).to_string();
        if n > 0 {
            text.push(' ');
            text.push_str(&tf("common.countParen", &st.lang, &[("count", &n.to_string())]));
        }
        let _ = s.set_text_content(&text);
    }
    if let Some(c) = el("opt-subfolder") {
        c.set_checked(st.create_subfolder);
    }
    if let Some(c) = el("opt-delete") {
        c.set_checked(st.delete_after);
    }
    if let Some(c) = el("after-close") {
        c.set_checked(st.auto_close);
    }
    if let Some(c) = el("after-open") {
        c.set_checked(st.open_after);
    }
    if let Some(b) = el("btn-ok") {
        b.set_disabled(st.final_dest().is_empty() || st.starting);
    }
    mark_selection(doc, st);
}

/// 폼/진행 화면 전환 + 오버레이 + 버튼, 진행으로 처음 갈 때만 창을 줄인다
fn sync_screen(win: &Window, shared: &Shared) {
    let doc = win.view.document();
    let (screen, running, need_pw, show_cf, first_job) = {
        let mut st = shared.borrow_mut();
        let first = st.screen == Screen::Job && !st.centered_once;
        if first {
            st.centered_once = true;
        }
        (st.screen, st.job.phase == Phase::Running, st.need_password, st.show_conflict, first)
    };
    if first_job {
        win.min_size.set(JOB_SIZE);
        win.resize_to(JOB_SIZE.0, JOB_SIZE.1);
    }
    let el = |id: &str| doc.get_element_by_id(id);
    if let Some(f) = el("form") {
        dom::show_el(f, screen == Screen::Form);
    }
    if let Some(j) = el("job") {
        dom::show_el(j, screen == Screen::Job);
    }
    if let Some(b) = el("btn-job-cancel") {
        dom::show_el(b, running);
    }
    if let Some(b) = el("btn-job-open") {
        dom::show_el(b, !running);
    }
    if let Some(b) = el("btn-job-close") {
        dom::show_el(b, !running);
    }
    if let Some(o) = el("ov-password") {
        dom::show_el(o, need_pw);
    }
    if let Some(o) = el("ov-conflict") {
        dom::show_el(o, !need_pw && show_cf);
    }
    if screen == Screen::Job {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        st.job.title = t("progress.extracting", &lang).to_string();
        st.job.badge = if st.batch_mode() {
            tf("progress.batchItem", &lang, &[("index", &(st.batch_index + 1).to_string()), ("count", &st.batch.len().to_string())])
        } else {
            String::new()
        };
        st.job.render(&doc, &lang);
    }
}

fn render_job(hwnd: HWND, shared: &Shared) {
    if let Some(w) = wnd::get(hwnd) {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        st.job.render(&w.view.document(), &lang);
    }
}

fn refresh(shared: &Shared) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        sync_form(&w.view.document(), &shared.borrow());
        sync_screen(&w, shared);
    }
}

fn set_form_error(shared: &Shared, msg: &str) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        let doc = w.view.document();
        for id in ["form-error", "job-notice"] {
            if let Some(e) = doc.get_element_by_id(id) {
                let _ = e.set_text_content(msg);
                dom::show_el(e, !msg.is_empty());
            }
        }
    }
}

/// 진행 화면을 결과로 마감
fn finish_with(shared: &Shared, status: &str, message: String) {
    {
        let mut st = shared.borrow_mut();
        st.screen = Screen::Job;
        st.job.finish(status, message, Instant::now());
        st.job.current = if status == "ok" || status == "warning" {
            format!("{}: {}", t("log.extractDone", &st.lang), st.final_dest())
        } else {
            String::new()
        };
        st.job_id = None;
        st.starting = false;
        wnd::kill_timer(st.hwnd, TIMER_TICK);
    }
    refresh(shared);
    take_pending(shared);
}

/// 미뤄 둔 요청을 한가해지는 순간 회수
fn take_pending(shared: &Shared) {
    let ctx = {
        let mut st = shared.borrow_mut();
        if st.busy() {
            return;
        }
        st.pending.pop_front()
    };
    if let Some(ctx) = ctx {
        restart(shared, ctx);
    }
}

// ── 액션 ──────────────────────────────────────────────────

/// 배치의 현재 항목(각 아카이브를 자기 대상 폴더로)
fn run_batch_item(shared: &Shared) {
    {
        let mut st = shared.borrow_mut();
        let Some(item) = st.batch.get(st.batch_index).cloned() else { return };
        st.job_id = None;
        st.starting = false;
        st.archive = item.archive;
        st.dest = item.dest;
        st.create_subfolder = false;
        st.scope_selected = false;
        st.selected.clear();
        st.password.clear();
        st.conflicts_checked = false;
        st.decisions.clear();
    }
    confirm_then_extract(shared);
}

/// 배치의 다음 항목으로, 마지막이면 배치 마감(warning = 어느 항목이든 문제)
fn batch_next_or_finish(shared: &Shared) {
    let last = {
        let mut st = shared.borrow_mut();
        st.batch_issue = true;
        st.batch_index + 1 >= st.batch.len()
    };
    if last {
        let msg = t("extract.doneEnd", &shared.borrow().lang).to_string();
        finish_with(shared, "warning", msg);
    } else {
        shared.borrow_mut().batch_index += 1;
        run_batch_item(shared);
    }
}

/// 충돌 검사 후 겹치면 확인 창, 없으면 즉시 시작, 폼/빠른 해제/배치 모두 경유
fn confirm_then_extract(shared: &Shared) {
    if shared.borrow().starting {
        return;
    }
    let (final_dest, archive, keep_paths, selected, password, lang, in_form) = {
        let st = shared.borrow();
        (
            st.final_dest(),
            st.archive.clone(),
            !st.flatten,
            st.current_selected(),
            if st.password.is_empty() { None } else { Some(st.password.clone()) },
            st.lang.clone(),
            st.screen == Screen::Form,
        )
    };
    if final_dest.is_empty() {
        let msg = t("extract.noDest", &lang).to_string();
        if in_form {
            set_form_error(shared, &msg);
        } else {
            finish_with(shared, "error", msg);
        }
        return;
    }
    let checked = ops::check_conflicts(&archive, &final_dest, keep_paths, &selected, password);
    match checked {
        Ok(list) => {
            let mut st = shared.borrow_mut();
            st.conflicts = list;
            st.conflicts_checked = true;
        }
        Err(e) => {
            {
                let mut st = shared.borrow_mut();
                st.conflicts.clear();
                st.conflicts_checked = false;
            }
            // 암호가 없어 목록을 못 읽은 경우만 예외, 해제를 시작해 암호를 묻는다
            if e.code != "password_required" && e.code != "wrong_password" {
                let msg = err_text(&e.code, &e.message, &lang);
                if shared.borrow().batch_mode() {
                    shared.borrow_mut().job.note([msg]);
                    batch_next_or_finish(shared);
                } else {
                    finish_with(shared, "error", msg);
                }
                return;
            }
        }
    }
    let has_conflicts = !shared.borrow().conflicts.is_empty();
    if has_conflicts {
        {
            let mut st = shared.borrow_mut();
            st.decisions.clear();
            st.conflict_index = 0;
            st.show_conflict = true;
        }
        sync_conflict(shared);
        refresh(shared);
        return;
    }
    start_extract(shared);
}

/// 충돌 창의 문구, 현재 파일과 남은 개수
fn sync_conflict(shared: &Shared) {
    let st = shared.borrow();
    let Some(w) = wnd::get(st.hwnd) else { return };
    let doc = w.view.document();
    let name = st.conflicts.get(st.conflict_index).cloned().unwrap_or_default();
    if let Some(f) = doc.get_element_by_id("cf-file") {
        let _ = f.set_text_content(&tf("extract.conflictExists", &st.lang, &[("name", &name)]));
        let _ = f.set_attribute("title", &name);
    }
    if let Some(a) = doc.get_element_by_id("cf-all-text") {
        let remain = st.conflicts.len().saturating_sub(st.conflict_index);
        let _ = a.set_text_content(&tf("extract.conflictApplyAll", &st.lang, &[("count", &remain.to_string())]));
    }
    if let Some(r) = doc.get_element_by_id("cf-overwrite") {
        r.set_checked(true);
    }
}

/// extract 호출 → 진행 화면
fn start_extract(shared: &Shared) {
    let (hwnd, archive, dest, selected, keep_paths, decisions, password) = {
        let mut st = shared.borrow_mut();
        st.starting = true;
        (
            st.hwnd,
            st.archive.clone(),
            st.final_dest(),
            st.current_selected(),
            !st.flatten,
            st.decisions.clone(),
            if st.password.is_empty() { None } else { Some(st.password.clone()) },
        )
    };
    set_form_error(shared, "");
    match ops::extract(hwnd.0 as isize, archive, dest, selected, keep_paths, "overwrite", decisions, password) {
        Ok(id) => {
            {
                let mut st = shared.borrow_mut();
                st.job_id = Some(id);
                st.starting = false;
                st.need_password = false;
                st.show_conflict = false;
                st.screen = Screen::Job;
                st.job.percent = 0;
                st.job.current.clear();
                st.job.start(Instant::now());
            }
            wnd::set_timer(hwnd, TIMER_TICK, 1000);
            refresh(shared);
        }
        Err(e) => {
            let (msg, in_form) = {
                let mut st = shared.borrow_mut();
                st.starting = false;
                (err_text(&e.code, &e.message, &st.lang), st.screen == Screen::Form)
            };
            if in_form {
                set_form_error(shared, &msg);
                refresh(shared);
            } else {
                finish_with(shared, "error", msg);
            }
        }
    }
}

/// 작업 실패, 암호 필요/오류는 진행 화면 위에 암호 창, 배치는 로그로 남기고 다음으로
fn on_job_errored(shared: &Shared, code: &str, message: &str) {
    let (batch, lang) = {
        let st = shared.borrow();
        (st.batch_mode(), st.lang.clone())
    };
    let pw = code == "password_required" || code == "wrong_password";
    if batch && !pw {
        shared.borrow_mut().job.note([err_text(code, message, &lang)]);
        batch_next_or_finish(shared);
        return;
    }
    if pw {
        {
            let mut st = shared.borrow_mut();
            st.job_id = None;
            st.starting = false;
            st.need_password = true;
            st.password.clear();
        }
        let hwnd = shared.borrow().hwnd;
        if let Some(w) = wnd::get(hwnd) {
            let doc = w.view.document();
            let st = shared.borrow();
            if let Some(f) = doc.get_element_by_id("pw-file") {
                let _ = f.set_text_content(&file_name_of(&st.archive));
            }
            if let Some(e) = doc.get_element_by_id("pw-error") {
                let _ = e.set_text_content(t("extract.wrongPassword", &st.lang));
                dom::show_el(e, code == "wrong_password");
            }
            if let Some(i) = doc.get_element_by_id("pw-input") {
                let _ = i.set_value("");
                i.focus();
            }
        }
        refresh(shared);
        return;
    }
    finish_with(shared, "error", err_text(code, message, &lang));
}

/// 작업 완료, 압축 파일 삭제, 창 닫기, 대상 폴더 열기 옵션 반영
fn on_job_finished(shared: &Shared, status: &str, missing: &[zipmania_archive::MissingItem], missing_total: usize) {
    shared.borrow_mut().finishing = true;
    finish_job(shared, status, missing, missing_total);
    shared.borrow_mut().finishing = false;
    take_pending(shared);
}

fn finish_job(shared: &Shared, status: &str, missing: &[zipmania_archive::MissingItem], missing_total: usize) {
    let (lang, batch, delete_after, archive) = {
        let st = shared.borrow();
        (st.lang.clone(), st.batch_mode(), st.delete_after, st.archive.clone())
    };
    let lines = missing_log_lines(&lang, missing, missing_total, t("log.extractFailed", &lang));
    let missing_count = missing_total.max(missing.len());
    if batch {
        // 취소 = 배치 전체의 취소
        if status == "canceled" {
            finish_with(shared, "canceled", t("extract.doneCanceled", &lang).to_string());
            return;
        }
        if status == "ok" && delete_after {
            let _ = std::fs::remove_file(&archive);
        }
        if status != "ok" {
            let mut st = shared.borrow_mut();
            st.batch_issue = true;
            st.job.note(lines);
            st.job.failed += missing_count;
        }
        let last = {
            let st = shared.borrow();
            st.batch_index + 1 >= st.batch.len()
        };
        if !last {
            shared.borrow_mut().batch_index += 1;
            run_batch_item(shared);
            return;
        }
        let (issue, folders) = {
            let st = shared.borrow();
            let mut folders: Vec<String> = Vec::new();
            for item in &st.batch {
                let f = to_os_path(&item.dest);
                if !folders.contains(&f) {
                    folders.push(f);
                }
            }
            (st.batch_issue, folders)
        };
        finish_with(shared, if issue { "warning" } else { "ok" }, t("extract.doneEnd", &lang).to_string());
        // 배치 = 모든 항목이 문제없이 끝났을 때만, 압축 창 배치와 같은 기준 (D3.27)
        after_done(shared, !issue, folders);
        return;
    }

    let ok = status == "ok" || status == "warning";
    {
        let mut st = shared.borrow_mut();
        if ok {
            st.job.percent = 100;
        }
        st.job.note(lines);
        st.job.failed += missing_count;
    }
    if status == "ok" && delete_after {
        if let Err(e) = std::fs::remove_file(&archive) {
            let line = format!("{}{e}", t("extract.logDeleteFailed", &lang));
            shared.borrow_mut().job.note([line]);
        }
    }
    let message = match status {
        "canceled" => t("extract.doneCanceled", &lang),
        "warning" => t("extract.doneWarn", &lang),
        "ok" => t("extract.doneOk", &lang),
        _ => t("extract.doneEnd", &lang),
    }
    .to_string();
    finish_with(shared, status, message);
    let folder = shared.borrow().final_dest();
    after_done(shared, ok, vec![folder]);
}

/// 완료 후 동작([대상 폴더 열기], [창 닫기]), 단일/배치 공용, ok 아니면 없음 (D3.27)
fn after_done(shared: &Shared, ok: bool, folders: Vec<String>) {
    if !ok {
        return;
    }
    let (open_after, auto_close, hwnd, pending) = {
        let st = shared.borrow();
        (st.open_after, st.auto_close, st.hwnd, !st.pending.is_empty())
    };
    if open_after {
        for f in folders.iter().filter(|f| !f.is_empty()) {
            let _ = fsdir::open_folder(f);
        }
    }
    // 미뤄 둔 요청이 자동 닫기보다 먼저
    if auto_close && !pending {
        if let Some(w) = wnd::get(hwnd) {
            w.close();
        }
    }
}

/// 완료 후 동작 체크박스를 설정에 저장, 소급 없음, 저장 직전 파일 재읽기 후 병합
fn persist_after_options(shared: &Shared) {
    let (auto_close, open_after) = {
        let st = shared.borrow();
        (st.auto_close, st.open_after)
    };
    let (mut s, trusted) = settings::load_checked();
    if !trusted {
        return;
    }
    s.extract_auto_close = auto_close;
    s.extract_open_folder = open_after;
    if settings::save(&s).is_ok() {
        wnd::broadcast_settings(&s);
    }
}

// ── 리스너 ────────────────────────────────────────────────

/// 이벤트 대상에서 가장 가까운 data-index 행
fn row_index_of(target: Element<'_>) -> Option<usize> {
    let mut e = Some(target);
    while let Some(el) = e {
        if let Some(i) = el.attribute("data-index") {
            return i.parse().ok();
        }
        if el.attribute("id").as_deref() == Some("tree") {
            return None;
        }
        e = el.parent();
    }
    None
}

fn wire(doc: Document<'_>, shared: &Shared) {
    let el = |id: &str| doc.get_element_by_id(id);

    // 주소줄, Enter/포커스 이탈 = change
    if let Some(input) = el("dest") {
        let sh = shared.clone();
        input.on("change", move |ev| {
            let v = ev.target().value().trim().to_string();
            reveal_to(&doc, &sh, &v);
            sync_form(&doc, &sh.borrow());
        });
    }
    // 바로가기
    if let Some(quick) = el("quick") {
        let sh = shared.clone();
        quick.on("click", move |ev| {
            let mut e = Some(ev.target());
            while let Some(x) = e {
                if let Some(p) = x.attribute("data-path") {
                    reveal_to(&doc, &sh, &p);
                    sync_form(&doc, &sh.borrow());
                    return;
                }
                e = x.parent();
            }
        });
    }
    // 트리: 클릭 = 선택(화살표는 펼침), 더블클릭 = 펼침/접기, 우클릭 = 메뉴
    if let Some(tree) = el("tree") {
        let sh = shared.clone();
        tree.on("click", move |ev| {
            let target = ev.target();
            let Some(i) = row_index_of(target) else { return };
            let on_chev = {
                let mut e = Some(target);
                let mut hit = false;
                while let Some(x) = e {
                    if x.attribute("data-chev").is_some() {
                        hit = true;
                        break;
                    }
                    if x.attribute("data-index").is_some() {
                        break;
                    }
                    e = x.parent();
                }
                hit
            };
            if on_chev {
                toggle_row(&doc, &sh, i);
            } else {
                let path = sh.borrow().tree.get(i).map(|r| r.path.clone()).unwrap_or_default();
                sh.borrow_mut().dest = path;
                sync_form(&doc, &sh.borrow());
            }
        });
        let sh = shared.clone();
        tree.on("dblclick", move |ev| {
            if let Some(i) = row_index_of(ev.target()) {
                toggle_row(&doc, &sh, i);
            }
        });
        let sh = shared.clone();
        tree.on("mousedown", move |ev| {
            if ev.button() != 2 {
                return;
            }
            let Some(i) = row_index_of(ev.target()) else { return };
            let path = sh.borrow().tree.get(i).map(|r| r.path.clone()).unwrap_or_default();
            {
                let mut st = sh.borrow_mut();
                st.dest = path.clone();
                st.menu_path = path;
            }
            sync_form(&doc, &sh.borrow());
            let (mx, my) = ev.mouse();
            // 리스너 안에서는 doc 만 쓴다, wire 의 지역 클로저(el)는 스택을 빌려 잡으므로 여기서 부르면 죽는다
            let (bx, by) = doc.get_element_by_id("browser").map(|b| (b.bounding_rect().x, b.bounding_rect().y)).unwrap_or((0.0, 0.0));
            open_menu(&doc, mx - bx, my - by);
        });
    }
    // 메뉴 밖 클릭 = 닫기, Escape = 닫기
    if let Some(browser) = el("browser") {
        let sh = shared.clone();
        browser.on("mousedown", move |ev| {
            if ev.button() != 0 {
                return;
            }
            let mut e = Some(ev.target());
            while let Some(x) = e {
                if x.attribute("id").as_deref() == Some("menu") {
                    return;
                }
                e = x.parent();
            }
            close_menu(&doc, &sh);
        });
    }
    if let Some(b) = el("menu-new") {
        let sh = shared.clone();
        b.on("click", move |_| {
            let name = t("folderPicker.newFolder", &sh.borrow().lang);
            if let Some(m) = doc.get_element_by_id("menu-new") {
                dom::show_el(m, false);
            }
            if let Some(n) = doc.get_element_by_id("menu-name") {
                dom::show_el(n, true);
            }
            if let Some(i) = doc.get_element_by_id("new-folder") {
                let _ = i.set_value(name);
                i.focus();
                // 선택 범위는 UTF-8 바이트 오프셋
                let _ = i.set_selection(0, name.len() as u32);
            }
        });
    }
    if let Some(i) = el("new-folder") {
        let sh = shared.clone();
        i.on("keydown", move |ev| {
            if ev.key_code() == key::ENTER {
                confirm_new_folder(&doc, &sh);
            } else if ev.key_code() == key::ESCAPE {
                close_menu(&doc, &sh);
            }
        });
    }
    if let Some(b) = el("new-folder-ok") {
        let sh = shared.clone();
        b.on("click", move |_| confirm_new_folder(&doc, &sh));
    }
    // 스플리터
    if let Some(g) = el("gutter") {
        let sh = shared.clone();
        g.on("mousedown", move |_| {
            sh.borrow_mut().dragging = true;
            if let Some(b) = doc.get_element_by_id("browser") {
                b.class_list().add("dragging");
            }
        });
    }
    {
        let sh = shared.clone();
        doc.body().on("mousemove", move |ev| {
            if !sh.borrow().dragging {
                return;
            }
            let Some(b) = doc.get_element_by_id("browser") else { return };
            let rc = b.bounding_rect();
            let mx = ev.mouse().0;
            let mut w = if ui::doc_rtl(&doc) { rc.x + rc.w - mx } else { mx - rc.x };
            let max = rc.w - TREE_MIN;
            if w < QUICK_MIN {
                w = QUICK_MIN;
            }
            if w > max {
                w = max.max(QUICK_MIN);
            }
            sh.borrow_mut().quick_width = w;
            if let Some(q) = doc.get_element_by_id("quick") {
                let _ = q.set_attribute("style", &format!("width:{w}px"));
            }
        });
        let sh = shared.clone();
        doc.body().on("mouseup", move |_| {
            if sh.borrow().dragging {
                sh.borrow_mut().dragging = false;
                if let Some(b) = doc.get_element_by_id("browser") {
                    b.class_list().remove("dragging");
                }
            }
        });
        let sh = shared.clone();
        doc.body().on("keydown", move |ev| {
            if ev.key_code() == key::ESCAPE && !sh.borrow().menu_path.is_empty() {
                close_menu(&doc, &sh);
            }
        });
    }
    // 범위, 옵션
    for (id, which) in [("scope-all", 0u8), ("scope-sel", 1)] {
        if let Some(r) = el(id) {
            let sh = shared.clone();
            r.on("change", move |ev| {
                if ev.target().is_checked() {
                    sh.borrow_mut().scope_selected = which == 1;
                }
            });
        }
    }
    if let Some(c) = el("opt-subfolder") {
        let sh = shared.clone();
        c.on("change", move |ev| {
            sh.borrow_mut().create_subfolder = ev.target().is_checked();
            sync_form(&doc, &sh.borrow());
        });
    }
    if let Some(c) = el("opt-delete") {
        let sh = shared.clone();
        c.on("change", move |ev| sh.borrow_mut().delete_after = ev.target().is_checked());
    }
    if let Some(c) = el("after-close") {
        let sh = shared.clone();
        c.on("change", move |ev| {
            sh.borrow_mut().auto_close = ev.target().is_checked();
            persist_after_options(&sh);
        });
    }
    if let Some(c) = el("after-open") {
        let sh = shared.clone();
        c.on("change", move |ev| {
            sh.borrow_mut().open_after = ev.target().is_checked();
            persist_after_options(&sh);
        });
    }
    // 폼 버튼
    if let Some(b) = el("btn-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| close_window(&sh));
    }
    if let Some(b) = el("btn-ok") {
        let sh = shared.clone();
        b.on("click", move |_| {
            // 주소줄에 친 값이 아직 change 로 안 들어왔을 수 있다
            if let Some(i) = doc.get_element_by_id("dest") {
                let v = i.value().trim().to_string();
                if !v.is_empty() {
                    sh.borrow_mut().dest = v;
                }
            }
            confirm_then_extract(&sh);
        });
    }
    // 진행 화면 버튼
    if let Some(b) = el("btn-job-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| {
            if let Some(id) = sh.borrow().job_id.clone() {
                ops::cancel(&id);
            }
        });
    }
    if let Some(b) = el("btn-job-open") {
        let sh = shared.clone();
        b.on("click", move |_| {
            let d = sh.borrow().final_dest();
            let _ = fsdir::open_folder(&d);
        });
    }
    if let Some(b) = el("btn-job-close") {
        let sh = shared.clone();
        b.on("click", move |_| close_window(&sh));
    }
    // 암호 창
    if let Some(i) = el("pw-input") {
        let sh = shared.clone();
        i.on("keydown", move |ev| {
            if ev.key_code() == key::ENTER {
                submit_password(&doc, &sh);
            }
        });
    }
    if let Some(b) = el("pw-ok") {
        let sh = shared.clone();
        b.on("click", move |_| submit_password(&doc, &sh));
    }
    if let Some(b) = el("pw-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| cancel_password(&sh));
    }
    // 충돌 창
    if let Some(b) = el("cf-ok") {
        let sh = shared.clone();
        b.on("click", move |_| confirm_conflict_choice(&doc, &sh));
    }
    if let Some(b) = el("cf-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| cancel_conflict(&sh));
    }
}

fn toggle_row(doc: &Document<'_>, shared: &Shared, i: usize) {
    let (has, expanded) = {
        let st = shared.borrow();
        let Some(r) = st.tree.get(i) else { return };
        (r.has_children, r.expanded)
    };
    if !has {
        return;
    }
    if expanded {
        collapse_row(&mut shared.borrow_mut(), i);
    } else {
        expand_row(shared, i);
    }
    render_tree(doc, &shared.borrow());
    mark_selection(doc, &shared.borrow());
}

fn open_menu(doc: &Document<'_>, x: f32, y: f32) {
    let el = |id: &str| doc.get_element_by_id(id);
    if let Some(m) = el("menu") {
        // RTL = 메뉴가 누른 자리의 왼쪽으로 펼침
        let style = match doc.get_element_by_id("browser").filter(|_| ui::doc_rtl(doc)) {
            Some(b) => format!("right:{}px;top:{y}px", b.bounding_rect().w - x),
            None => format!("left:{x}px;top:{y}px"),
        };
        let _ = m.set_attribute("style", &style);
        dom::show_el(m, true);
    }
    if let Some(b) = el("menu-new") {
        dom::show_el(b, true);
    }
    if let Some(n) = el("menu-name") {
        dom::show_el(n, false);
    }
    if let Some(e) = el("menu-error") {
        dom::show_el(e, false);
    }
}

fn close_menu(doc: &Document<'_>, shared: &Shared) {
    shared.borrow_mut().menu_path.clear();
    if let Some(m) = doc.get_element_by_id("menu") {
        dom::show_el(m, false);
    }
}

fn confirm_new_folder(doc: &Document<'_>, shared: &Shared) {
    let name = doc.get_element_by_id("new-folder").map(|i| i.value()).unwrap_or_default();
    let parent = shared.borrow().menu_path.clone();
    if name.trim().is_empty() || parent.is_empty() {
        return;
    }
    match fsdir::create_directory(&parent, &name) {
        Ok(created) => {
            close_menu(doc, shared);
            // 만든 폴더가 보이도록 부모를 다시 읽는다
            let idx = {
                let st = shared.borrow();
                st.tree.iter().position(|r| norm(&r.path) == norm(&parent))
            };
            if let Some(i) = idx {
                let mut st = shared.borrow_mut();
                if st.tree[i].expanded {
                    collapse_row(&mut st, i);
                }
                st.tree[i].has_children = true;
            }
            reveal_to(doc, shared, &created);
            sync_form(doc, &shared.borrow());
        }
        Err(key) => {
            if let Some(e) = doc.get_element_by_id("menu-error") {
                let _ = e.set_text_content(zipmania_i18n::text(key, &shared.borrow().lang));
                dom::show_el(e, true);
            }
        }
    }
}

fn close_window(shared: &Shared) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        w.close();
    }
}

/// 암호 입력 후 재시도, 진행 화면 유지 + 같은 대상으로 재시작
fn submit_password(doc: &Document<'_>, shared: &Shared) {
    let pw = doc.get_element_by_id("pw-input").map(|i| i.value()).unwrap_or_default();
    if pw.is_empty() {
        return;
    }
    let checked = {
        let mut st = shared.borrow_mut();
        st.password = pw;
        st.need_password = false;
        st.conflicts_checked
    };
    // 암호 부재로 충돌 검사를 못 했으면 지금 재실행, 그냥 시작하면 묻기인데도 덮어쓰기
    if !checked {
        confirm_then_extract(shared);
    } else {
        start_extract(shared);
    }
}

/// 암호 입력 취소, 이 작업을 취소로 마감(배치는 이 항목만 건너뜀)
fn cancel_password(shared: &Shared) {
    let (batch, lang, name) = {
        let mut st = shared.borrow_mut();
        st.need_password = false;
        (st.batch_mode(), st.lang.clone(), file_name_of(&st.archive))
    };
    if batch {
        shared.borrow_mut().job.note([tf("extract.passwordSkipped", &lang, &[("name", &name)])]);
        batch_next_or_finish(shared);
        return;
    }
    finish_with(shared, "canceled", t("extract.doneCanceled", &lang).to_string());
}

/// 충돌 창 [확인], 선택 기록 후 다음 파일로, 모든 파일에 적용이면 남은 전부에 적용하고 시작
fn confirm_conflict_choice(doc: &Document<'_>, shared: &Shared) {
    let choice = if doc.get_element_by_id("cf-skip").map(|r| r.is_checked()).unwrap_or(false) {
        "skip"
    } else if doc.get_element_by_id("cf-rename").map(|r| r.is_checked()).unwrap_or(false) {
        "rename"
    } else {
        "overwrite"
    };
    let all = doc.get_element_by_id("cf-all").map(|c| c.is_checked()).unwrap_or(false);
    let more = {
        let mut st = shared.borrow_mut();
        if all {
            for i in st.conflict_index..st.conflicts.len() {
                let k = st.conflicts[i].clone();
                st.decisions.insert(k, choice.to_string());
            }
            st.conflict_index = st.conflicts.len();
        } else {
            let k = st.conflicts[st.conflict_index].clone();
            st.decisions.insert(k, choice.to_string());
            st.conflict_index += 1;
        }
        st.conflict_index < st.conflicts.len()
    };
    if more {
        sync_conflict(shared);
        return;
    }
    shared.borrow_mut().show_conflict = false;
    start_extract(shared);
}

/// 충돌 창 [취소], 배치면 이 항목만 건너뛰기, 빠른 해제는 취소로 마감, 폼이면 폼 복귀
fn cancel_conflict(shared: &Shared) {
    let (batch, auto, lang, name) = {
        let mut st = shared.borrow_mut();
        st.show_conflict = false;
        (st.batch_mode(), st.auto_mode, st.lang.clone(), file_name_of(&st.archive))
    };
    if batch {
        shared.borrow_mut().job.note([tf("extract.conflictSkipped", &lang, &[("name", &name)])]);
        batch_next_or_finish(shared);
        return;
    }
    if auto {
        finish_with(shared, "canceled", t("extract.doneCanceled", &lang).to_string());
        return;
    }
    refresh(shared);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 작업_중에_온_요청은_온_순서대로_남는다() {
        let shared: Shared = Rc::new(RefCell::new(State::new(&settings::Settings::default(), "ko")));
        shared.borrow_mut().starting = true;
        for a in ["a.zip", "b.zip", "c.zip"] {
            request(&shared, ExtractContext { archive: a.into(), ..Default::default() });
        }
        let left = || shared.borrow().pending.iter().map(|c| c.archive.clone()).collect::<Vec<_>>();
        take_pending(&shared);
        assert_eq!(left(), ["a.zip", "b.zip", "c.zip"], "작업 중에는 꺼내지 않는다");
        shared.borrow_mut().starting = false;
        take_pending(&shared);
        assert_eq!(left(), ["b.zip", "c.zip"]);
    }

    #[test]
    fn 경로_헬퍼() {
        assert_eq!(parent_dir("D:\\a\\b.zip"), "D:\\a");
        assert_eq!(base_no_ext("D:\\a\\backup.tar.gz"), "backup.tar");
        assert_eq!(join_path("D:\\a\\", "x"), "D:\\a\\x");
        assert_eq!(join_path("D:/a", "x"), "D:\\a\\x");
        assert!(is_ancestor("D:\\", "D:\\a\\b"));
        assert!(!is_ancestor("D:\\a", "D:\\a"));
        assert!(!is_ancestor("D:\\ab", "D:\\a\\b"));
    }
}
