//! 메인 창(뷰어 창도 같은 화면), 아카이브 목록(가상 표), 폴더 트리, 이미지 미리보기, 편집/검사, 파일 연결 안내
//! 목록/미리보기/항목 열기는 워커에서 돌고 결과는 JobEvent 로 이 창 앞에, 창 크기는 메인 창만 기억 (D3.19)

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use kilhoui::{key, mods, Document, Element};
use klib_dom as dom;
use crate::wnd::{HWND, LPARAM, WPARAM};
use zipmania_archive::{ArchiveEntry, ScanEntry, TestEntry};

use crate::jobs::{self, Fault, JobEvent, WM_JOB};
use crate::models::{CompressLaunch, ExtractContext};
use crate::screens::vlist::{reveal_row, row_index_of, snap_rows, VList};
use crate::settings;
use crate::text::{err_text, format_size, missing_log_lines, t, tf};
use crate::update::language_from;
use crate::wnd::{self, MenuItem, Window};
use crate::{fsdir, ops, shelldrag, ui, wingeom};

const CLASS: &str = "ZipManiaMain";
const TIMER_TICK: usize = 1;
const TIMER_TOAST: usize = 2;
const TOAST_MS: u32 = 2500;
const LEFT_MIN: f32 = 160.0;
const RIGHT_MIN: f32 = 320.0;
const DATE_W: f32 = 168.0;
const COL_MIN: [f32; 4] = [100.0, 60.0, 60.0, 56.0];
const DRAG_THRESHOLD: f32 = 4.0;
const EDITABLE_EXTS: [&str; 3] = ["7z", "zip", "tar"];
const IMAGE_EXTS: [&str; 13] =
    ["jpg", "jpeg", "jpe", "jfif", "png", "gif", "bmp", "webp", "ico", "svg", "tif", "tiff", "avif"];

/// 메뉴 항목 id
const M_EXTRACT: u32 = 1;
const M_EXTRACT_SEL: u32 = 2;
const M_EXTRACT_HERE: u32 = 3;
const M_RUN: u32 = 4;
const M_ADD: u32 = 5;
const M_DELETE_SEL: u32 = 6;
const M_SELECT_ALL: u32 = 7;
const M_REVEAL: u32 = 11;
const M_DELETE_ARCHIVE: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Size,
    Date,
}

/// 암호 창이 끝나면 이어 갈 동작
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PwMode {
    Open,
    Test,
    Scan,
    Entry,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepMode {
    Test,
    Scan,
}

/// 표의 한 행(현재 보기 기준), derived = 경로에서 유도한 폴더
#[derive(Debug, Clone)]
struct Row {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    packed: u64,
    modified: String,
}

/// 폴더 트리의 한 행(평면 목록, depth 로 들여쓰기)
#[derive(Debug, Clone)]
struct TreeRow {
    name: String,
    path: String,
    depth: usize,
    has_children: bool,
    expanded: bool,
}

/// 진행 중 작업(이 창 안의 편집), 진행률 패널
struct ActiveJob {
    id: String,
    percent: u8,
    current: String,
    started: Instant,
}

/// 무결성/보안 검사 다이얼로그
struct Report {
    mode: RepMode,
    job_id: Option<String>,
    done: bool,
    percent: u8,
    current: String,
    test: Vec<TestEntry>,
    scan: Vec<ScanEntry>,
    error: Option<String>,
}

/// 마퀴 선택(빈 영역 드래그), 콘텐츠 좌표
struct Marquee {
    sx: f32,
    sy: f32,
    base: Vec<String>,
}

struct State {
    hwnd: HWND,
    lang: String,
    is_main: bool,
    theme: String,
    // 아카이브
    archive: Option<String>,
    entries: Vec<ArchiveEntry>,
    current: String,
    flat: bool,
    sort_key: SortKey,
    sort_asc: bool,
    rows: Vec<Row>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    loading: bool,
    reload_pending: bool,
    name_enc: Option<String>,
    tree: Vec<TreeRow>,
    expanded: HashSet<String>,
    tree_focus: bool,
    list: VList,
    icons: HashSet<String>,
    // 미리보기
    preview_path: Option<String>,
    preview_seq: u32,
    preview_name: Option<String>,
    // 작업, 결과
    job: Option<ActiveJob>,
    // 도는 편집의 (추가, 삭제), 암호를 물은 뒤 다시 시작용
    edit: (Vec<String>, Vec<String>),
    toast_shown: bool,
    // 암호
    pw_mode: PwMode,
    pw_pending: Option<String>,
    // 검사
    rep: Option<Report>,
    rep_list: VList,
    // 표시 상태
    left_width: f32,
    col_w: [f32; 4],
    gutter_drag: bool,
    resizing: Option<(usize, f32, f32)>,
    marquee: Option<Marquee>,
    drag_start: Option<(f32, f32, usize)>,
    pending_single: Option<String>,
    geom: wingeom::Geom,
    // 파일 연결 안내(메인 창만)
    assoc_ext: String,
    assoc_show: bool,
    assoc_working: bool,
    picker_opened: bool,
    // 창이 뜨기 전에 온 열기 요청
    queued_open: VecDeque<String>,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static MAIN: RefCell<Option<(HWND, Shared)>> = const { RefCell::new(None) };
    static VIEWERS: RefCell<Vec<(HWND, Shared)>> = const { RefCell::new(Vec::new()) };
}

impl State {
    fn busy(&self) -> bool {
        self.job.is_some() || self.loading
    }

    fn archive_name(&self) -> String {
        self.archive.as_deref().map(file_name_of).unwrap_or_default()
    }

    fn can_edit(&self) -> bool {
        self.archive.as_deref().map(|a| EDITABLE_EXTS.contains(&ext_of(a).as_str())).unwrap_or(false)
    }

    fn has_folders(&self) -> bool {
        self.entries.iter().any(|e| e.is_dir || e.path.contains('/'))
    }

    fn rep_running(&self) -> bool {
        self.rep.as_ref().map(|r| !r.done).unwrap_or(false)
    }

    fn cols_style(&self) -> String {
        let w = &self.col_w;
        let min = w.iter().sum::<f32>() + DATE_W;
        format!(
            "grid-template-columns:{}px {}px {}px {}px minmax({DATE_W}px, 1fr);min-width:{min}px",
            w[0], w[1], w[2], w[3]
        )
    }

    /// 현재 보기 행 다시 계산(정렬 포함)
    fn recompute_rows(&mut self) {
        let rows = if self.flat { flat_rows(&self.entries) } else { children_of(&self.entries, &self.current) };
        self.rows = sort_rows(rows, self.sort_key, self.sort_asc);
        if self.cursor.map(|c| c >= self.rows.len()).unwrap_or(false) {
            self.cursor = self.rows.len().checked_sub(1);
        }
    }

    fn recompute_tree(&mut self) {
        let folders = folder_paths(&self.entries);
        self.expanded.insert(String::new());
        self.tree = tree_rows(&self.archive_name(), &folders, &self.expanded);
    }

    /// 현재 폴더의 조상을 전부 펼친다
    fn reveal_current(&mut self) {
        let mut acc = String::new();
        for p in self.current.split('/').filter(|s| !s.is_empty()) {
            acc = if acc.is_empty() { p.to_string() } else { format!("{acc}/{p}") };
            self.expanded.insert(acc.clone());
        }
    }
}

// ── 순수 헬퍼 ─────────────────────────────────────────────

fn file_name_of(p: &str) -> String {
    p.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(p).to_string()
}

/// 캡션 정본, 아카이브가 열려 있으면 "파일 이름 - 앱 이름"
/// 메인 창과 뷰어 창이 같은 규칙, 열기/닫기/언어 변경이 전부 여기를 지난다
fn window_title(lang: &str, archive: Option<&str>) -> String {
    let app = t("app.name", lang);
    match archive {
        Some(a) => format!("{} - {app}", file_name_of(a)),
        None => app.to_string(),
    }
}

/// 지금 상태로 창 제목을 다시 적는다
fn sync_title(shared: &Shared) {
    let (hwnd, lang, archive) = {
        let st = shared.borrow();
        (st.hwnd, st.lang.clone(), st.archive.clone())
    };
    if let Some(w) = wnd::get(hwnd) {
        w.set_title(&window_title(&lang, archive.as_deref()));
    }
}

fn ext_of(p: &str) -> String {
    let base = file_name_of(p);
    match base.rfind('.') {
        Some(i) if i > 0 => base[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn parent_dir(p: &str) -> String {
    match p.rfind(['/', '\\']) {
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}

fn is_image_path(p: &str) -> bool {
    IMAGE_EXTS.contains(&ext_of(p).as_str())
}

/// 평면 보기 행, 파일만, 이름 = 전체 경로
fn flat_rows(all: &[ArchiveEntry]) -> Vec<Row> {
    all.iter()
        .filter(|e| !e.is_dir)
        .map(|e| Row {
            name: e.path.clone(),
            path: e.path.clone(),
            is_dir: false,
            size: e.size,
            packed: e.packed_size,
            modified: e.modified.clone(),
        })
        .collect()
}

/// 내부 경로의 직속 자식, 중간 폴더가 엔트리에 없어도 경로에서 유도
fn children_of(all: &[ArchiveEntry], current: &str) -> Vec<Row> {
    let prefix = if current.is_empty() { String::new() } else { format!("{current}/") };
    let mut out: Vec<Row> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for e in all {
        let Some(rel) = e.path.strip_prefix(prefix.as_str()) else { continue };
        if rel.is_empty() {
            continue;
        }
        match rel.find('/') {
            None => {
                let row = Row {
                    name: rel.to_string(),
                    path: e.path.clone(),
                    is_dir: e.is_dir,
                    size: e.size,
                    packed: e.packed_size,
                    modified: e.modified.clone(),
                };
                // 유도 폴더가 먼저 왔어도 실제 메타로 덮는다
                match index.get(rel) {
                    Some(&i) => out[i] = row,
                    None => {
                        index.insert(rel.to_string(), out.len());
                        out.push(row);
                    }
                }
            }
            Some(slash) => {
                let folder = &rel[..slash];
                if !index.contains_key(folder) {
                    index.insert(folder.to_string(), out.len());
                    out.push(Row {
                        name: folder.to_string(),
                        path: format!("{prefix}{folder}"),
                        is_dir: true,
                        size: 0,
                        packed: 0,
                        modified: String::new(),
                    });
                }
            }
        }
    }
    out
}

fn name_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

/// 폴더 우선 + 정렬 기준, 같으면 이름(방향 무관)
fn sort_rows(mut rows: Vec<Row>, key: SortKey, asc: bool) -> Vec<Row> {
    rows.sort_by(|a, b| {
        if a.is_dir != b.is_dir {
            return if a.is_dir { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
        }
        let r = match key {
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Date => a.modified.cmp(&b.modified),
            SortKey::Name => name_cmp(&a.name, &b.name),
        };
        if r == std::cmp::Ordering::Equal && key != SortKey::Name {
            return name_cmp(&a.name, &b.name);
        }
        if asc { r } else { r.reverse() }
    });
    rows
}

/// 엔트리 → 폴더 경로 집합(명시 폴더 + 경로 유도), 정렬됨
fn folder_paths(all: &[ArchiveEntry]) -> Vec<String> {
    let mut set: HashSet<String> = HashSet::new();
    for e in all {
        let parts: Vec<&str> = e.path.split('/').filter(|p| !p.is_empty()).collect();
        let upto = if e.is_dir { parts.len() } else { parts.len().saturating_sub(1) };
        let mut acc = String::new();
        for p in parts.iter().take(upto) {
            acc = if acc.is_empty() { p.to_string() } else { format!("{acc}/{p}") };
            set.insert(acc.clone());
        }
    }
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort_by(|a, b| name_cmp(a, b));
    v
}

/// 폴더 집합 + 펼침 상태 → 보이는 트리 행(루트 포함)
fn tree_rows(root_name: &str, folders: &[String], expanded: &HashSet<String>) -> Vec<TreeRow> {
    let has_child = |path: &str| -> bool {
        let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
        folders.iter().any(|f| f.starts_with(&prefix) && f.len() > prefix.len() && !f[prefix.len()..].contains('/'))
    };
    let mut out = vec![TreeRow {
        name: root_name.to_string(),
        path: String::new(),
        depth: 0,
        has_children: has_child(""),
        expanded: true,
    }];
    fn walk(parent: &str, depth: usize, folders: &[String], expanded: &HashSet<String>, out: &mut Vec<TreeRow>) {
        let prefix = if parent.is_empty() { String::new() } else { format!("{parent}/") };
        let mut kids: Vec<&String> = folders
            .iter()
            .filter(|f| f.starts_with(&prefix) && f.len() > prefix.len() && !f[prefix.len()..].contains('/'))
            .collect();
        kids.sort_by(|a, b| name_cmp(a, b));
        for k in kids {
            let child_prefix = format!("{k}/");
            let has = folders.iter().any(|f| f.starts_with(&child_prefix));
            let open = expanded.contains(k.as_str());
            out.push(TreeRow {
                name: k[prefix.len()..].to_string(),
                path: k.clone(),
                depth,
                has_children: has,
                expanded: open,
            });
            if has && open {
                walk(k, depth + 1, folders, expanded, out);
            }
        }
    }
    walk("", 1, folders, expanded, &mut out);
    out
}

fn format_modified(m: &str) -> String {
    let s = m.split('.').next().unwrap_or("").trim();
    if s.is_empty() { "—".into() } else { s.to_string() }
}

fn crc_hex(v: Option<u32>) -> String {
    match v {
        Some(n) => format!("{n:08X}"),
        None => "—".into(),
    }
}

// ── 열기 ─────────────────────────────────────────────

fn new_state(is_main: bool) -> Shared {
    let s = settings::load();
    let lang = language_from(&s.language);
    Rc::new(RefCell::new(State {
        hwnd: HWND::default(),
        lang,
        is_main,
        theme: s.theme.clone(),
        archive: None,
        entries: Vec::new(),
        current: String::new(),
        flat: false,
        sort_key: SortKey::Name,
        sort_asc: true,
        rows: Vec::new(),
        selected: HashSet::new(),
        anchor: None,
        cursor: None,
        loading: false,
        reload_pending: false,
        name_enc: None,
        tree: Vec::new(),
        expanded: HashSet::new(),
        tree_focus: false,
        list: VList::new("files", "vspacer", "vrows"),
        icons: HashSet::new(),
        preview_path: None,
        preview_seq: 0,
        preview_name: None,
        job: None,
        edit: (Vec::new(), Vec::new()),
        toast_shown: false,
        pw_mode: PwMode::Open,
        pw_pending: None,
        rep: None,
        rep_list: VList::new("rep-body", "rep-spacer", "rep-rows"),
        left_width: 240.0,
        col_w: [280.0, 94.0, 110.0, 90.0],
        gutter_drag: false,
        resizing: None,
        marquee: None,
        drag_start: None,
        pending_single: None,
        geom: wingeom::Geom::default(),
        assoc_ext: String::new(),
        assoc_show: false,
        assoc_working: false,
        picker_opened: false,
        queued_open: VecDeque::new(),
    }))
}

fn create_window(shared: &Shared, title: &str, show: bool) -> HWND {
    let s = settings::load_checked();
    let (w, h) = if s.1 { wingeom::restore_size(&s.0) } else { (wingeom::DEF_W, wingeom::DEF_H) };
    let win = wnd::create(
        &wnd::Spec {
            class: CLASS,
            title,
            width: w,
            height: h,
            min_width: wingeom::MIN_W,
            min_height: wingeom::MIN_H,
            resizable: true,
            dialog: false,
            owner: None,
        },
        Some(Box::new(Handler { state: shared.clone() })),
    );
    let hwnd = win.hwnd;
    shared.borrow_mut().hwnd = hwnd;
    ui::register_images(&win.view);
    render(&win, shared);
    win.accept_files();
    if show {
        show_window(&win, s.1 && s.0.window_maximized);
    }
    hwnd
}

/// 표시 + 최대화 복원 + 표시 뒤에야 되는 것(행 높이)
fn show_window(win: &Window, maximized: bool) {
    win.show();
    if maximized {
        win.maximize();
    }
}

/// 메인 창(프로세스에 하나), show false = 숨긴 채(셸 기능 창 전용 실행), 나중에 focus_main 으로 띄운다
pub fn open_main(show: bool) -> HWND {
    if let Some((h, _)) = MAIN.with(|m| m.borrow().clone()) {
        return h;
    }
    let shared = new_state(true);
    let title = window_title(&shared.borrow().lang, None);
    let hwnd = create_window(&shared, &title, show);
    MAIN.with(|m| *m.borrow_mut() = Some((hwnd, shared.clone())));
    if show {
        assoc_pick(&shared);
    }
    hwnd
}

/// 뷰어 창(중첩 아카이브, 두 번째 열기), 제목 규칙과 크기 규칙은 메인 창과 같다
pub fn open_viewer(archive: String) -> HWND {
    let shared = new_state(false);
    let title = window_title(&shared.borrow().lang, Some(&archive));
    let hwnd = create_window(&shared, &title, true);
    VIEWERS.with(|v| v.borrow_mut().push((hwnd, shared.clone())));
    open_archive(&shared, archive, None);
    hwnd
}

/// 메인 창 복원, 표시, 앞으로(숨긴 채였으면 이때 처음 뜬다)
pub fn focus_main() {
    let Some((h, shared)) = MAIN.with(|m| m.borrow().clone()) else { return };
    let Some(w) = wnd::get(h) else { return };
    let first = !w.is_visible();
    if first {
        let s = settings::load_checked();
        show_window(&w, s.1 && s.0.window_maximized);
        assoc_pick(&shared);
        let queued: Vec<String> = shared.borrow_mut().queued_open.drain(..).collect();
        for a in queued {
            open_archive(&shared, a, None);
        }
    } else {
        w.focus();
    }
}

/// 탐색기 열기(--open) → 창 선택, ① 이미 그 파일을 연 창 → 앞으로 ② startup → 메인 창 ③ 새 뷰어 창
pub fn open_from_shell(path: String, startup: bool) {
    let mut opened: Vec<(HWND, Shared)> = VIEWERS.with(|v| v.borrow().clone());
    if let Some(m) = MAIN.with(|m| m.borrow().clone()) {
        opened.push(m);
    }
    for (h, sh) in &opened {
        let same = sh.borrow().archive.as_deref().map(|a| same_path(a, &path)).unwrap_or(false);
        if same {
            if let Some(w) = wnd::get(*h) {
                w.focus();
            }
            return;
        }
    }
    if startup {
        if let Some((_, sh)) = MAIN.with(|m| m.borrow().clone()) {
            focus_main();
            open_archive(&sh, path, None);
            return;
        }
    }
    open_viewer(path);
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

// ── 창 처리 ─────────────────────────────────────────────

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
        match id {
            TIMER_TICK => {
                let doc = win.view.document();
                render_progress(&doc, &self.state.borrow());
            }
            TIMER_TOAST => {
                wnd::kill_timer(win.hwnd, TIMER_TOAST);
                hide_toast(&win.view.document(), &self.state);
            }
            _ => {}
        }
    }

    fn sized(&self, win: &Window, w: i32, h: i32, maximized: bool) {
        let mut st = self.state.borrow_mut();
        if st.is_main {
            wingeom::track(&mut st.geom, win.is_visible(), w, h, maximized);
        }
        drop(st);
        // 보이는 행 수가 달라졌다
        render_rows(&win.view.document(), &self.state);
        fit_tree(&win.view.document());
        if self.state.borrow().rep.is_some() {
            render_report(&win.view.document(), &self.state);
        }
    }

    fn activate(&self, win: &Window, active: bool) {
        let opened = {
            let mut st = self.state.borrow_mut();
            let o = active && st.picker_opened;
            if o {
                st.picker_opened = false;
            }
            o
        };
        if opened {
            crate::assoc_picker::finish();
        }
        if active && self.state.borrow().is_main {
            assoc_refresh(&self.state);
            render_assoc(&win.view.document(), &self.state.borrow());
        }
    }

    fn destroyed(&self, win: &Window) {
        let hwnd = win.hwnd.0 as isize;
        jobs::discard(hwnd);
        let (is_main, geom) = {
            let mut st = self.state.borrow_mut();
            st.job = None;
            st.rep = None;
            (st.is_main, st.geom)
        };
        jobs::JOBS.retire_session(&hwnd.to_string());
        wnd::kill_timer(win.hwnd, TIMER_TICK);
        wnd::kill_timer(win.hwnd, TIMER_TOAST);
        if is_main {
            wingeom::save(&geom);
            MAIN.with(|m| *m.borrow_mut() = None);
        } else {
            VIEWERS.with(|v| v.borrow_mut().retain(|(h, _)| *h != win.hwnd));
        }
    }

    fn settings_changed(&self, win: &Window, s: &settings::Settings) {
        let (theme_changed, lang_changed) = {
            let mut st = self.state.borrow_mut();
            let tc = st.theme != s.theme;
            st.theme = s.theme.clone();
            let lang = language_from(&s.language);
            let lc = st.lang != lang;
            st.lang = lang;
            (tc, lc)
        };
        if lang_changed {
            // 문구가 통째로 바뀐다, 문서를 다시 만들고 상태로 다시 채운다
            render(win, &self.state);
            sync_title(&self.state);
        } else if theme_changed {
            ui::apply_theme(&win.view, &ui::MAIN, ui::theme(&s.theme));
        }
        if self.state.borrow().is_main {
            assoc_refresh(&self.state);
            render_assoc(&win.view.document(), &self.state.borrow());
        }
    }

    /// 아카이브 1개 = 열기, 그 외 = 압축 창(입력 채움), 작업 중이면 무시
    fn files_dropped(&self, win: &Window, paths: Vec<String>) {
        if paths.is_empty() || self.state.borrow().busy() {
            return;
        }
        // 편집할 수 있는 아카이브가 열려 있으면 드롭 = 추가(묻고), 아니면 아카이브 하나 = 열기, 나머지 = 새 압축
        let (editable, archive, lang) = {
            let st = self.state.borrow();
            (st.can_edit() && !st.rep_running(), st.archive.clone(), st.lang.clone())
        };
        if let (true, Some(archive)) = (editable, archive) {
            let name = file_name_of(&archive);
            let count = paths.len().to_string();
            let text = tf("edit.addDroppedConfirm", &lang, &[("count", &count), ("name", &name)]);
            if wnd::confirm(win.hwnd, t("toolbar.addFile", &lang), &text, false) {
                start_edit(&win.view.document(), &self.state, paths, Vec::new(), None);
            }
            return;
        }
        if paths.len() == 1 && zipmania_archive::is_archive_path(&paths[0]) {
            open_archive(&self.state, paths.into_iter().next().unwrap_or_default(), None);
        } else {
            crate::screens::compress::open(CompressLaunch { inputs: paths, ..Default::default() }, Some(win.hwnd));
        }
    }
}

/// 워커 이벤트 분배
fn dispatch(shared: &Shared, ev: JobEvent) {
    match ev {
        JobEvent::Progress(p) => {
            let mut is_rep = false;
            {
                let mut st = shared.borrow_mut();
                if let Some(rep) = st.rep.as_mut() {
                    if rep.job_id.as_deref() == Some(&p.job_id) {
                        rep.percent = p.percent;
                        rep.current = p.current_file.clone();
                        is_rep = true;
                    }
                }
                if !is_rep {
                    if let Some(job) = st.job.as_mut() {
                        if job.id == p.job_id {
                            job.percent = p.percent;
                            job.current = p.current_file;
                        }
                    }
                }
            }
            with_doc(shared, |doc, sh| {
                if is_rep {
                    render_report(doc, sh);
                } else {
                    render_progress(doc, &sh.borrow());
                }
            });
        }
        JobEvent::Done(d) => on_job_done(shared, &d.job_id, &d.status, &d.missing, d.missing_total),
        JobEvent::Error(e) => on_job_error(shared, &e.job_id, &e.code, &e.message),
        JobEvent::TestReport { job_id, entries } => on_report(shared, &job_id, Some(entries), None),
        JobEvent::ScanReport { job_id, entries } => on_report(shared, &job_id, None, Some(entries)),
        JobEvent::Listed { archive, password, encoding, result } => on_listed(shared, archive, password, encoding, result),
        JobEvent::Preview { archive, inner, result } => on_preview(shared, &archive, &inner, result),
        JobEvent::EntryReady { archive, inner, result } => on_entry_ready(shared, &archive, &inner, result),
        JobEvent::Verified { .. } | JobEvent::FolderScanned { .. } => {}
    }
}

/// 창이 살아 있을 때만 문서를 들고 f
fn with_doc(shared: &Shared, f: impl FnOnce(&Document<'_>, &Shared)) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        f(&w.view.document(), shared);
    }
}

// ── 렌더 ─────────────────────────────────────────────

fn render(win: &Window, shared: &Shared) {
    let (src, theme) = {
        let st = shared.borrow();
        (ui::html(&ui::MAIN, &st.lang), ui::theme(&st.theme))
    };
    let _ = win.view.load_html(&src);
    ui::apply_dir(&win.view, &shared.borrow().lang);
    ui::apply_theme(&win.view, &ui::MAIN, theme);
    {
        let mut st = shared.borrow_mut();
        st.list.row_h = 0.0;
        st.rep_list.row_h = 0.0;
        st.icons.clear();
        st.preview_name = None;
        st.preview_path = None;
    }
    let doc = win.view.document();
    wire(doc, shared);
    refresh_all(&doc, shared);
}

fn refresh_all(doc: &Document<'_>, shared: &Shared) {
    {
        let st = shared.borrow();
        if let Some(lp) = doc.get_element_by_id("left-pane") {
            let _ = lp.set_attribute("style", &format!("width:{}px", st.left_width));
        }
        sync_head(doc, &st);
    }
    render_screen(doc, &shared.borrow());
    render_toolbar(doc, &shared.borrow());
    render_sort(doc, &shared.borrow());
    render_tree(doc, shared);
    render_rows(doc, shared);
    render_status(doc, &shared.borrow());
    render_progress(doc, &shared.borrow());
    render_assoc(doc, &shared.borrow());
    render_pw(doc, &shared.borrow());
    if shared.borrow().rep.is_some() {
        render_report(doc, shared);
    }
    update_preview(doc, shared);
}

/// 아카이브 유무에 따라 작업 영역/빈 화면
fn render_screen(doc: &Document<'_>, st: &State) {
    let open = st.archive.is_some();
    dom::show(*doc, "workspace", open);
    dom::show(*doc, "empty", !open);
}

fn render_toolbar(doc: &Document<'_>, st: &State) {
    let open = st.archive.is_some();
    let busy = st.busy();
    let editable = st.can_edit();
    dom::set_disabled(*doc, "tb-open", busy);
    dom::set_disabled(*doc, "tb-extract", !open || busy);
    dom::set_disabled(*doc, "tb-new", busy);
    dom::set_disabled(*doc, "tb-add", !editable || busy);
    dom::set_disabled(*doc, "tb-remove", !editable || busy || st.selected.is_empty());
    dom::set_disabled(*doc, "tb-test", !open || busy);
    dom::set_disabled(*doc, "tb-scan", !open || busy);
    dom::set_disabled(*doc, "tb-flat", !open || !st.has_folders());
    if let Some(b) = doc.get_element_by_id("tb-flat") {
        b.class_list().set("active", st.flat);
    }
    dom::set_disabled(*doc, "empty-open", busy);
    dom::set_disabled(*doc, "empty-new", busy);
}

fn render_sort(doc: &Document<'_>, st: &State) {
    for (id, key) in [("s-name", SortKey::Name), ("s-size", SortKey::Size), ("s-date", SortKey::Date)] {
        if let Some(e) = doc.get_element_by_id(id) {
            let on = st.sort_key == key;
            dom::show_el(e, on);
            e.class_list().set("up", on && st.sort_asc);
            e.class_list().set("down", on && !st.sort_asc);
        }
    }
}

/// 확장자 아이콘 등록(한 번), 이름 = ico:<ext>, 폴더 = sys-folder.png
fn icon_name(doc: &Document<'_>, icons: &mut HashSet<String>, ext: &str, is_dir: bool) -> String {
    if is_dir {
        return "sys-folder.png".into();
    }
    let name = format!("ico:{ext}");
    if !icons.contains(&name) {
        if let Some(png) = crate::sysicon::icon_png(ext, false) {
            let _ = doc.set_image(&name, &png);
        }
        icons.insert(name.clone());
    }
    name
}

/// 폴더 트리 다시 그리기(요소 재생성, 행 수가 작다)
fn render_tree(doc: &Document<'_>, shared: &Shared) {
    let Some(tree) = doc.get_element_by_id("tree") else { return };
    for c in tree.children().collect::<Vec<_>>() {
        c.remove();
    }
    let mut st = shared.borrow_mut();
    if st.archive.is_none() {
        return;
    }
    let active = if st.flat { None } else { Some(st.current.clone()) };
    let root_ext = st.archive.as_deref().map(ext_of).unwrap_or_default();
    let State { tree: rows, icons, .. } = &mut *st;
    for (i, r) in rows.iter().enumerate() {
        let Ok(node) = doc.create_element("div") else { continue };
        let _ = node.set_attribute("class", if active.as_deref() == Some(r.path.as_str()) { "node active" } else { "node" });
        let _ = node.set_attribute("data-index", &i.to_string());
        let _ = node.set_attribute("style", &format!("padding-inline-start:{}px", r.depth * 14 + 6));
        if r.has_children {
            if let Ok(chev) = doc.create_element("img") {
                let _ = chev.set_attribute("class", "chev");
                let _ = chev.set_attribute("data-chev", "1");
                let _ = chev.set_attribute("src", if r.expanded { "chevron-down.svg" } else { "chevron.svg" });
                let _ = node.append_child(chev);
            }
        } else if let Ok(sp) = doc.create_element("span") {
            let _ = sp.set_attribute("class", "chev-space");
            let _ = node.append_child(sp);
        }
        if let Ok(fi) = doc.create_element("img") {
            let _ = fi.set_attribute("class", "fi");
            let src = if r.depth == 0 { icon_name(doc, icons, &root_ext, false) } else { "sys-folder.png".into() };
            let _ = fi.set_attribute("src", &src);
            let _ = node.append_child(fi);
        }
        if let Ok(name) = doc.create_element("span") {
            let _ = name.set_attribute("class", "name");
            let _ = name.set_attribute("dir", "auto");
            let _ = name.set_attribute("title", &r.name);
            let _ = name.set_text_content(&r.name);
            let _ = node.append_child(name);
        }
        let _ = tree.append_child(node);
    }
    drop(st);
    if let Ok(pad) = doc.create_element("div") {
        let _ = pad.set_attribute("class", "tree-pad");
        let _ = tree.append_child(pad);
    }
    fit_tree(doc);
}

/// 트리 행 높이 = 첫 노드 높이, 노드 없음/레이아웃 전 = 0
fn tree_row_h(tree: Element<'_>) -> f32 {
    tree.children()
        .find(|c| !c.is_text() && c.attribute("data-index").is_some())
        .map(|c| c.bounding_rect().h)
        .unwrap_or(0.0)
}

/// 트리 끝 여백(tree-pad) = 보이는 높이 mod 행 높이, 최대 스크롤도 행 높이의 배수 (D3.19)
fn fit_tree(doc: &Document<'_>) {
    let Some(tree) = doc.get_element_by_id("tree") else { return };
    let Some(pad) = tree.children().filter(|c| !c.is_text()).last().filter(|c| c.attribute("data-index").is_none()) else {
        return;
    };
    let row_h = tree_row_h(tree);
    if row_h <= 0.0 {
        return;
    }
    let n = tree.children().filter(|c| c.attribute("data-index").is_some()).count();
    let h = tree.bounding_rect().h;
    let total = n as f32 * row_h;
    let tail = if total > h { h % row_h } else { 0.0 };
    let _ = pad.set_attribute("style", &format!("height:{tail}px"));
}

/// 표의 보이는 행(가상 목록)
fn render_rows(doc: &Document<'_>, shared: &Shared) {
    let mut st = shared.borrow_mut();
    let count = if st.archive.is_some() { st.rows.len() } else { 0 };
    dom::show(*doc, "empty-folder", count == 0 && st.archive.is_some());
    let lang = st.lang.clone();
    let cols = st.cols_style();
    let folder = t("filetable.kindFolder", &lang);
    let file = t("filetable.kindFile", &lang);
    let State { list, rows, selected, icons, .. } = &mut *st;
    list.fill(doc, count, |r, i| {
        let Some(row) = rows.get(i) else { return };
        let _ = r.set_attribute("style", &cols);
        r.class_list().set("selected", selected.contains(&row.path));
        let cells: Vec<Element> = r.children().filter(|c| !c.is_text()).collect();
        if cells.len() < 5 {
            return;
        }
        let parts: Vec<Element> = cells[0].children().filter(|c| !c.is_text()).collect();
        let ext = ext_of(&row.name);
        if parts.len() >= 2 {
            let _ = parts[0].set_attribute("src", &icon_name(doc, icons, &ext, row.is_dir));
            let _ = parts[1].set_text_content(&row.name);
        }
        let _ = cells[0].set_attribute("title", &row.name);
        let _ = cells[1].set_text_content(&if row.is_dir { "—".into() } else { format_size(row.size) });
        let _ = cells[2].set_text_content(&if row.is_dir { "—".into() } else { format_size(row.packed) });
        let kind = if row.is_dir {
            folder.to_string()
        } else if ext.is_empty() {
            file.to_string()
        } else {
            ext.to_uppercase()
        };
        let _ = cells[3].set_text_content(&kind);
        let _ = cells[4].set_text_content(&format_modified(&row.modified));
    });
}

/// 헤더 행 = 컬럼 너비 + 본문 가로 스크롤만큼 시작 쪽 이동(thead 는 overflow:hidden 이라 scroll_to 무효)
/// scroll_x = LTR 0..max, RTL -max..0 → 어느 쪽이든 -|x|
fn sync_head(doc: &Document<'_>, st: &State) {
    let Some(h) = doc.get_element_by_id("head-row") else { return };
    let x = doc.get_element_by_id("files").map(|f| f.scroll_offset().0).unwrap_or(0.0);
    let _ = h.set_attribute("style", &format!("{};margin-inline-start:{}px", st.cols_style(), -x.abs()));
}

/// 마우스 → 목록 내용 좌표(vspacer 기준, 스크롤/글 방향 무관)
fn list_xy(doc: &Document<'_>, mx: f32, my: f32) -> Option<(f32, f32)> {
    let r = doc.get_element_by_id("vspacer")?.bounding_rect();
    Some((mx - r.x, my - r.y))
}

/// 선택 표시만 갱신(스크롤 없이)
fn mark_rows(doc: &Document<'_>, st: &State) {
    let Some(pool) = doc.get_element_by_id("vrows") else { return };
    for r in pool.children().filter(|c| !c.is_text()) {
        let sel = r
            .attribute("data-index")
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| st.rows.get(i))
            .map(|row| st.selected.contains(&row.path))
            .unwrap_or(false);
        r.class_list().set("selected", sel);
    }
}

fn render_status(doc: &Document<'_>, st: &State) {
    let Some(left) = doc.get_element_by_id("st-left") else { return };
    let Some(right) = doc.get_element_by_id("st-right") else { return };
    for c in left.children().chain(right.children()).collect::<Vec<_>>() {
        c.remove();
    }
    // 이름 인코딩 선택 = 옛 인코딩 이름이 있는 아카이브만 (D3.25)
    if let Some(sel) = doc.get_element_by_id("st-enc") {
        let enc = st.archive.as_ref().and(st.name_enc.as_deref());
        dom::show_el(sel, enc.is_some());
        if let Some(id) = enc {
            let _ = sel.set_value(id);
        }
    }
    if st.archive.is_none() {
        return;
    }
    let lang = &st.lang;
    let items = st.rows.len();
    let total: u64 = st.rows.iter().filter(|r| !r.is_dir).map(|r| r.size).sum();
    let packed: u64 = st.rows.iter().filter(|r| !r.is_dir).map(|r| r.packed).sum();
    let sel_count = st.selected.len();
    let sel_size: u64 = st.rows.iter().filter(|r| !r.is_dir && st.selected.contains(&r.path)).map(|r| r.size).sum();
    let add = |parent: Element<'_>, class: &str, text: &str| {
        if let Ok(s) = doc.create_element("span") {
            if !class.is_empty() {
                let _ = s.set_attribute("class", class);
            }
            let _ = s.set_text_content(text);
            let _ = parent.append_child(s);
        }
    };
    if items > 0 {
        add(left, "", &tf("status.items", lang, &[("count", &items.to_string())]));
        add(left, "dot", "·");
        add(left, "num", &format_size(total));
        if sel_count > 0 {
            add(left, "dot", "·");
            add(
                left,
                "sel",
                &tf("status.selected", lang, &[("count", &sel_count.to_string()), ("size", &format_size(sel_size))]),
            );
        }
    }
    if packed > 0 {
        let ratio = if total > 0 { ((packed as f64 / total as f64) * 100.0).round() as u64 } else { 0 };
        add(right, "", &tf("status.packed", lang, &[("size", &format_size(packed))]));
        add(right, "dot", "·");
        add(right, "", &tf("status.ratio", lang, &[("pct", &ratio.to_string())]));
    }
}

fn render_progress(doc: &Document<'_>, st: &State) {
    let Some(job) = &st.job else {
        dom::show(*doc, "progress", false);
        return;
    };
    dom::show(*doc, "progress", true);
    dom::set_text(*doc, "pg-kind", t("progress.compressing", &st.lang));
    dom::set_text(*doc, "pg-pct", &format!("{}%", job.percent));
    dom::set_text(*doc, "pg-file", if job.current.is_empty() { t("progress.preparing", &st.lang) } else { &job.current });
    let sec = job.started.elapsed().as_secs();
    dom::set_text(*doc, "pg-elapsed", &format!("{}:{:02}", sec / 60, sec % 60));
    if let Some(f) = doc.get_element_by_id("pg-fill") {
        let _ = f.set_attribute("style", &format!("width:{}%", job.percent));
    }
}

fn render_assoc(doc: &Document<'_>, st: &State) {
    dom::show(*doc, "assoc", st.is_main && st.assoc_show);
    if let Some(b) = doc.get_element_by_id("assoc-msg") {
        b.set_disabled(st.assoc_working);
        let text = if st.assoc_working {
            t("app.assocBannerWorking", &st.lang).to_string()
        } else {
            tf("app.assocBannerAsk", &st.lang, &[("ext", &st.assoc_ext.to_uppercase())])
        };
        let _ = b.set_text_content(&text);
    }
}

fn render_pw(doc: &Document<'_>, st: &State) {
    let open = st.pw_pending.is_some();
    dom::show(*doc, "pw-overlay", open);
    // 숨긴 입력 상자에 포커스가 남으면 그 뒤의 Escape/Enter 가 body 에 닿지 않는다
    if !open {
        if let Some(i) = doc.get_element_by_id("pw-input") {
            i.blur();
        }
    }
    if let Some(ok) = doc.get_element_by_id("pw-ok") {
        let _ = ok.set_text_content(t(if st.loading { "common.checking" } else { "common.open" }, &st.lang));
        let empty = doc.get_element_by_id("pw-input").map(|i| i.value().is_empty()).unwrap_or(true);
        ok.set_disabled(st.loading || empty);
    }
}

fn show_pw(doc: &Document<'_>, shared: &Shared, mode: PwMode, pending: String, error: Option<String>) {
    {
        let mut st = shared.borrow_mut();
        st.pw_mode = mode;
        st.pw_pending = Some(pending);
    }
    if let Some(e) = doc.get_element_by_id("pw-error") {
        let _ = e.set_text_content(error.as_deref().unwrap_or(""));
        dom::show_el(e, error.is_some());
    }
    render_pw(doc, &shared.borrow());
    if let Some(i) = doc.get_element_by_id("pw-input") {
        i.focus();
    }
}

fn close_pw(doc: &Document<'_>, shared: &Shared) {
    shared.borrow_mut().pw_pending = None;
    if let Some(i) = doc.get_element_by_id("pw-input") {
        let _ = i.set_value("");
    }
    render_pw(doc, &shared.borrow());
}

/// 오류 알림줄(열기 실패), None = 숨김
fn set_alert(doc: &Document<'_>, msg: Option<&str>) {
    dom::show(*doc, "alert", msg.is_some());
    dom::set_text(*doc, "alert-msg", msg.unwrap_or(""));
}

/// 작업 결과, 오류는 하단 고정 줄, 나머지는 가운데 토스트(잠시 뒤 사라짐)
fn show_result(doc: &Document<'_>, shared: &Shared, status: &str, message: &str) {
    let hwnd = shared.borrow().hwnd;
    if status == "error" {
        dom::show(*doc, "result", true);
        dom::set_text(*doc, "result-msg", message);
        return;
    }
    let (icon, cls) = match status {
        "warning" => ("⚠", "warn"),
        "canceled" => ("⨯", "cancel"),
        _ => ("✓", "ok"),
    };
    if let Some(card) = doc.get_element_by_id("toast-card") {
        let _ = card.set_attribute("class", &format!("toast {cls}"));
    }
    dom::set_text(*doc, "toast-icon", icon);
    dom::set_text(*doc, "toast-msg", message);
    dom::show(*doc, "toast", true);
    shared.borrow_mut().toast_shown = true;
    wnd::set_timer(hwnd, TIMER_TOAST, TOAST_MS);
}

/// 탐색기 끌어 놓기의 놓는 순간 해제 = 모달 진행 창, owner = 이 창 (D3.15)
fn drop_extractor(hwnd: HWND, archive: String, paths: Vec<String>) -> shelldrag::ExtractOnDrop {
    #[cfg(windows)]
    return Box::new(move |base: &std::path::Path| crate::screens::dragout::run(hwnd, &archive, base, paths.clone()));
    #[cfg(not(windows))]
    {
        let _ = (hwnd, archive, paths);
        Box::new(|_: &std::path::Path| false)
    }
}

fn hide_toast(doc: &Document<'_>, shared: &Shared) {
    shared.borrow_mut().toast_shown = false;
    dom::show(*doc, "toast", false);
}

// ── 미리보기 ─────────────────────────────────────────────

/// 선택이 이미지 파일 하나면 워커에 읽기 요청, 같은 대상이면 아무것도 안 함
fn update_preview(doc: &Document<'_>, shared: &Shared) {
    let target = {
        let st = shared.borrow();
        if st.archive.is_none() || st.selected.len() != 1 {
            None
        } else {
            let path = st.selected.iter().next().cloned().unwrap_or_default();
            st.entries
                .iter()
                .find(|e| e.path == path)
                .filter(|e| !e.is_dir && is_image_path(&e.path))
                .map(|e| (e.path.clone(), e.size))
        }
    };
    let path = target.as_ref().map(|(p, _)| p.clone());
    if path == shared.borrow().preview_path {
        return;
    }
    let (hwnd, archive, lang) = {
        let mut st = shared.borrow_mut();
        st.preview_path = path.clone();
        st.preview_seq += 1;
        (st.hwnd, st.archive.clone().unwrap_or_default(), st.lang.clone())
    };
    clear_preview_image(doc, shared);
    let Some((inner, size)) = target else {
        dom::show(*doc, "preview", false);
        return;
    };
    dom::show(*doc, "preview", true);
    if size > ops::PREVIEW_MAX_BYTES {
        preview_message(doc, t("errors.previewTooBig", &lang), true);
        return;
    }
    preview_message(doc, t("preview.loading", &lang), false);
    ops::read_preview(hwnd.0 as isize, archive, inner);
}

fn preview_message(doc: &Document<'_>, msg: &str, err: bool) {
    dom::show(*doc, "preview-img", false);
    if let Some(m) = doc.get_element_by_id("preview-msg") {
        let _ = m.set_text_content(msg);
        dom::show_el(m, true);
        m.class_list().set("err", err);
    }
}

fn clear_preview_image(doc: &Document<'_>, shared: &Shared) {
    if let Some(old) = shared.borrow_mut().preview_name.take() {
        doc.remove_image(&old);
    }
    if let Some(img) = doc.get_element_by_id("preview-img") {
        let _ = img.set_attribute("src", "");
        dom::show_el(img, false);
    }
}

fn on_preview(shared: &Shared, archive: &str, inner: &str, result: Result<Vec<u8>, Fault>) {
    let (current, seq, lang) = {
        let st = shared.borrow();
        let ok = st.archive.as_deref() == Some(archive) && st.preview_path.as_deref() == Some(inner);
        (ok, st.preview_seq, st.lang.clone())
    };
    if !current {
        return;
    }
    with_doc(shared, |doc, sh| match result {
        Ok(bytes) => {
            let name = format!("preview:{seq}");
            let _ = doc.set_image(&name, &bytes);
            if doc.image_size(&name).is_none() {
                doc.remove_image(&name);
                preview_message(doc, t("errors.previewFailed", &lang), true);
                return;
            }
            clear_preview_image(doc, sh);
            sh.borrow_mut().preview_name = Some(name.clone());
            dom::show(*doc, "preview-msg", false);
            if let Some(img) = doc.get_element_by_id("preview-img") {
                let _ = img.set_attribute("src", &name);
                dom::show_el(img, true);
            }
        }
        Err((code, message)) => {
            let text = err_text(&code, &message, &lang);
            let text = if text.is_empty() { t("errors.previewFailed", &lang).to_string() } else { text };
            preview_message(doc, &text, true);
        }
    });
}

// ── 아카이브 열기, 탐색, 선택 ─────────────────────────────────

/// 목록 요청(워커), 결과는 on_listed
fn open_archive(shared: &Shared, path: String, password: Option<String>) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        if st.loading {
            return;
        }
        st.loading = true;
        st.hwnd
    };
    with_doc(shared, |doc, sh| {
        set_alert(doc, None);
        render_toolbar(doc, &sh.borrow());
        render_pw(doc, &sh.borrow());
    });
    ops::list_archive(hwnd.0 as isize, path, password);
}

fn on_listed(
    shared: &Shared,
    archive: String,
    _password: Option<String>,
    encoding: Option<String>,
    result: Result<Vec<ArchiveEntry>, Fault>,
) {
    let again = {
        let mut st = shared.borrow_mut();
        st.loading = false;
        std::mem::take(&mut st.reload_pending)
    };
    let listed = result.is_ok();
    with_doc(shared, |doc, sh| {
        match result {
            Ok(list) => {
                {
                    let mut st = sh.borrow_mut();
                    let same = st.archive.as_deref() == Some(archive.as_str());
                    st.entries = list
                        .into_iter()
                        .map(|mut e| {
                            e.path = e.path.replace('\\', "/");
                            e
                        })
                        .collect();
                    st.archive = Some(archive.clone());
                    st.name_enc = encoding;
                    if !same {
                        st.current.clear();
                        st.flat = false;
                        st.expanded.clear();
                    } else if !st.current.is_empty()
                        && !st.entries.iter().any(|e| e.path.starts_with(&format!("{}/", st.current)) || e.path == st.current)
                    {
                        st.current.clear();
                    }
                    st.selected.clear();
                    st.anchor = None;
                    st.cursor = None;
                    st.pw_pending = None;
                    st.recompute_tree();
                    st.recompute_rows();
                }
                if let Some(i) = doc.get_element_by_id("pw-input") {
                    let _ = i.set_value("");
                }
                if let Some(f) = doc.get_element_by_id("files") {
                    f.scroll_to(0.0, 0.0);
                }
                sync_title(sh);
                refresh_all(doc, sh);
            }
            Err((code, message)) => {
                let lang = sh.borrow().lang.clone();
                match code.as_str() {
                    "password_required" => show_pw(doc, sh, PwMode::Open, archive, None),
                    "wrong_password" => {
                        show_pw(doc, sh, PwMode::Open, archive, Some(t("errors.wrong_password", &lang).to_string()))
                    }
                    _ => {
                        let text = err_text(&code, &message, &lang);
                        let text = if text.is_empty() { t("errors.openFailed", &lang).to_string() } else { text };
                        set_alert(doc, Some(&text));
                        render_pw(doc, &sh.borrow());
                    }
                }
                render_toolbar(doc, &sh.borrow());
            }
        }
    });
    if again && listed {
        reload_entries(shared);
    }
}

/// 편집/이름 인코딩 변경 뒤 목록 재로드, 폴더/평면 보기 유지
/// 읽는 중의 요청 = 그 읽기가 끝난 뒤 1회 (D3.25)
fn reload_entries(shared: &Shared) {
    {
        let mut st = shared.borrow_mut();
        if st.loading {
            st.reload_pending = true;
            return;
        }
    }
    let archive = shared.borrow().archive.clone();
    if let Some(a) = archive {
        open_archive(shared, a, None);
    }
}

fn navigate_to(doc: &Document<'_>, shared: &Shared, path: &str) {
    navigate(doc, shared, path, true);
}

/// 폴더 이동, open_self = 그 폴더 자신도 펼침(트리 키 이동은 false)
fn navigate(doc: &Document<'_>, shared: &Shared, path: &str, open_self: bool) {
    {
        let mut st = shared.borrow_mut();
        let keep_closed = !open_self && !st.expanded.contains(path);
        st.current = path.to_string();
        st.flat = false;
        st.selected.clear();
        st.anchor = None;
        st.cursor = None;
        st.reveal_current();
        if keep_closed {
            st.expanded.remove(path);
        }
        st.recompute_tree();
        st.recompute_rows();
    }
    if let Some(f) = doc.get_element_by_id("files") {
        f.scroll_to(0.0, 0.0);
    }
    after_view_change(doc, shared);
}

/// 폴더 트리 키 처리(위아래 이동, 왼쪽 접기/부모, 오른쪽 펼치기/첫 자식), 처리했으면 true
fn tree_key(doc: &Document<'_>, shared: &Shared, code: u32) -> bool {
    let (total, cur, page) = {
        let st = shared.borrow();
        let cur = if st.flat { None } else { st.tree.iter().position(|r| r.path == st.current) };
        (st.tree.len(), cur, tree_page(doc))
    };
    if total == 0 {
        return false;
    }
    let next = match code {
        key::DOWN => cur.map(|c| (c + 1).min(total - 1)).unwrap_or(0),
        key::UP => cur.map(|c| c.saturating_sub(1)).unwrap_or(0),
        key::PAGE_DOWN => cur.map(|c| (c + page).min(total - 1)).unwrap_or(0),
        key::PAGE_UP => cur.map(|c| c.saturating_sub(page)).unwrap_or(0),
        key::HOME => 0,
        key::END => total - 1,
        key::LEFT | key::RIGHT => {
            let Some(c) = cur else { return false };
            let (row, parent) = {
                let st = shared.borrow();
                let row = st.tree[c].clone();
                let parent = st.tree[..c].iter().rposition(|r| r.depth + 1 == row.depth);
                (row, parent)
            };
            if code == key::RIGHT {
                if !row.has_children {
                    return true;
                }
                if !row.expanded {
                    set_expanded(doc, shared, &row.path, true);
                    return true;
                }
                (c + 1).min(total - 1)
            } else if row.expanded && row.depth > 0 {
                set_expanded(doc, shared, &row.path, false);
                return true;
            } else {
                match parent {
                    Some(p) => p,
                    None => return true,
                }
            }
        }
        _ => return false,
    };
    if cur != Some(next) {
        let path = shared.borrow().tree[next].path.clone();
        navigate(doc, shared, &path, false);
    }
    reveal_tree_node(doc, shared);
    true
}

/// 트리 노드 펼침/접기
fn set_expanded(doc: &Document<'_>, shared: &Shared, path: &str, on: bool) {
    {
        let mut st = shared.borrow_mut();
        if on {
            st.expanded.insert(path.to_string());
        } else {
            st.expanded.remove(path);
        }
        st.recompute_tree();
    }
    render_tree(doc, shared);
    reveal_tree_node(doc, shared);
}

/// 트리 한 화면 행 수
fn tree_page(doc: &Document<'_>) -> usize {
    let Some(tree) = doc.get_element_by_id("tree") else { return 1 };
    let h = tree.bounding_rect().h;
    let row = tree.children().next().map(|c| c.bounding_rect().h).unwrap_or(0.0);
    if row <= 0.0 {
        return 1;
    }
    ((h / row) as usize).saturating_sub(1).max(1)
}

/// 현재 폴더 노드를 트리 보이는 자리로
fn reveal_tree_node(doc: &Document<'_>, shared: &Shared) {
    let idx = {
        let st = shared.borrow();
        if st.flat {
            return;
        }
        st.tree.iter().position(|r| r.path == st.current)
    };
    let Some(idx) = idx else { return };
    let Some(tree) = doc.get_element_by_id("tree") else { return };
    reveal_row(tree, idx, tree_row_h(tree));
}

fn toggle_flat(doc: &Document<'_>, shared: &Shared) {
    {
        let mut st = shared.borrow_mut();
        st.flat = !st.flat;
        st.selected.clear();
        st.anchor = None;
        st.cursor = None;
        st.recompute_rows();
    }
    if let Some(f) = doc.get_element_by_id("files") {
        f.scroll_to(0.0, 0.0);
    }
    after_view_change(doc, shared);
}

fn set_sort(doc: &Document<'_>, shared: &Shared, key: SortKey) {
    {
        let mut st = shared.borrow_mut();
        if st.sort_key == key {
            st.sort_asc = !st.sort_asc;
        } else {
            st.sort_key = key;
            st.sort_asc = true;
        }
        st.recompute_rows();
        st.cursor = None;
        st.anchor = None;
    }
    render_sort(doc, &shared.borrow());
    render_rows(doc, shared);
}

fn after_view_change(doc: &Document<'_>, shared: &Shared) {
    render_toolbar(doc, &shared.borrow());
    render_tree(doc, shared);
    render_rows(doc, shared);
    render_status(doc, &shared.borrow());
    update_preview(doc, shared);
}

fn after_selection_change(doc: &Document<'_>, shared: &Shared) {
    mark_rows(doc, &shared.borrow());
    render_toolbar(doc, &shared.borrow());
    render_status(doc, &shared.borrow());
    update_preview(doc, shared);
}

fn set_selection(shared: &Shared, paths: impl IntoIterator<Item = String>) {
    let mut st = shared.borrow_mut();
    st.selected = paths.into_iter().collect();
}

fn select_all(doc: &Document<'_>, shared: &Shared) {
    let paths: Vec<String> = shared.borrow().rows.iter().map(|r| r.path.clone()).collect();
    set_selection(shared, paths);
    after_selection_change(doc, shared);
}

/// 범위 선택(anchor..idx)
fn select_range(shared: &Shared, idx: usize) {
    let mut st = shared.borrow_mut();
    let a = st.anchor.filter(|a| *a < st.rows.len()).unwrap_or(idx);
    let (lo, hi) = (a.min(idx), a.max(idx));
    st.selected = st.rows[lo..=hi].iter().map(|r| r.path.clone()).collect();
    st.anchor = Some(a);
    st.cursor = Some(idx);
}

/// 커서 이동, extend = Shift 범위, 아니면 그 행 하나
fn move_to(doc: &Document<'_>, shared: &Shared, idx: usize, extend: bool) {
    let total = shared.borrow().rows.len();
    if idx >= total {
        return;
    }
    if extend {
        select_range(shared, idx);
    } else {
        let mut st = shared.borrow_mut();
        let path = st.rows[idx].path.clone();
        st.selected = HashSet::from([path]);
        st.anchor = Some(idx);
        st.cursor = Some(idx);
    }
    // scroll_to 가 scroll 이벤트를 그 자리에서 돌린다(render_rows 가 빌린다), 빌림을 놓고 부른다
    let list = shared.borrow().list;
    list.ensure_visible(doc, idx);
    render_rows(doc, shared);
    after_selection_change(doc, shared);
}

/// 폴더 = 진입, 파일 = 캐시에 풀어 열기
fn activate_row(doc: &Document<'_>, shared: &Shared, idx: usize) {
    let row = shared.borrow().rows.get(idx).cloned();
    let Some(row) = row else { return };
    if row.is_dir {
        navigate_to(doc, shared, &row.path);
    } else {
        open_inner_entry(shared, row.path, None);
    }
}

fn open_inner_entry(shared: &Shared, inner: String, password: Option<String>) {
    let (hwnd, archive) = {
        let st = shared.borrow();
        (st.hwnd, st.archive.clone())
    };
    let Some(archive) = archive else { return };
    ops::open_entry(hwnd.0 as isize, archive, inner, password);
}

fn on_entry_ready(shared: &Shared, archive: &str, inner: &str, result: Result<Option<String>, Fault>) {
    if shared.borrow().archive.as_deref() != Some(archive) {
        return;
    }
    with_doc(shared, |doc, sh| {
        let lang = sh.borrow().lang.clone();
        match result {
            Ok(nested) => {
                if sh.borrow().pw_mode == PwMode::Entry && sh.borrow().pw_pending.is_some() {
                    close_pw(doc, sh);
                }
                if let Some(path) = nested {
                    open_viewer(path);
                }
            }
            Err((code, message)) => match code.as_str() {
                "password_required" => show_pw(doc, sh, PwMode::Entry, inner.to_string(), None),
                "wrong_password" => {
                    show_pw(doc, sh, PwMode::Entry, inner.to_string(), Some(t("errors.wrong_password", &lang).to_string()))
                }
                _ => {
                    let text = err_text(&code, &message, &lang);
                    let text = if text.is_empty() { t("errors.openEntryFailed", &lang).to_string() } else { text };
                    show_result(doc, sh, "error", &text);
                }
            },
        }
    });
}

// ── 암호 창 ─────────────────────────────────────────────

fn submit_password(doc: &Document<'_>, shared: &Shared) {
    let pw = doc.get_element_by_id("pw-input").map(|i| i.value()).unwrap_or_default();
    if pw.is_empty() {
        return;
    }
    let (mode, pending) = {
        let st = shared.borrow();
        (st.pw_mode, st.pw_pending.clone())
    };
    let Some(pending) = pending else { return };
    match mode {
        PwMode::Open => open_archive(shared, pending, Some(pw)),
        PwMode::Test => {
            close_pw(doc, shared);
            run_report(doc, shared, RepMode::Test, Some(pw));
        }
        PwMode::Scan => {
            close_pw(doc, shared);
            run_report(doc, shared, RepMode::Scan, Some(pw));
        }
        PwMode::Entry => open_inner_entry(shared, pending, Some(pw)),
        PwMode::Edit => {
            close_pw(doc, shared);
            let (add, remove) = std::mem::take(&mut shared.borrow_mut().edit);
            start_edit(doc, shared, add, remove, Some(pw));
        }
    }
}

// ── 편집 ─────────────────────────────────────────────

/// password None = 세션 암호, 암호가 없거나 틀리면 on_job_error 가 암호 창을 띄운다
fn start_edit(doc: &Document<'_>, shared: &Shared, add: Vec<String>, remove: Vec<String>, password: Option<String>) {
    let (hwnd, archive, lang) = {
        let st = shared.borrow();
        if st.busy() || st.rep_running() {
            return;
        }
        (st.hwnd, st.archive.clone(), st.lang.clone())
    };
    let Some(archive) = archive else { return };
    if !EDITABLE_EXTS.contains(&ext_of(&archive).as_str()) {
        show_result(doc, shared, "error", t("edit.unsupported", &lang));
        return;
    }
    dom::show(*doc, "result", false);
    shared.borrow_mut().edit = (add.clone(), remove.clone());
    match ops::start_edit(hwnd.0 as isize, archive, add, remove, password) {
        Ok(id) => {
            shared.borrow_mut().job =
                Some(ActiveJob { id, percent: 0, current: String::new(), started: Instant::now() });
            wnd::set_timer(hwnd, TIMER_TICK, 1000);
            render_progress(doc, &shared.borrow());
            render_toolbar(doc, &shared.borrow());
        }
        Err(e) => {
            let text = err_text(&e.code, &e.message, &lang);
            let text = if text.is_empty() { t("edit.failed", &lang).to_string() } else { text };
            show_result(doc, shared, "error", &text);
        }
    }
}

fn add_files(doc: &Document<'_>, shared: &Shared) {
    let (hwnd, lang, ok) = {
        let st = shared.borrow();
        (st.hwnd, st.lang.clone(), st.archive.is_some() && !st.busy())
    };
    if !ok {
        return;
    }
    let files = crate::filedlg::pick_paths(hwnd, t("dialog.pickFiles", &lang), false);
    if files.is_empty() {
        return;
    }
    start_edit(doc, shared, files, Vec::new(), None);
}

fn remove_selected(doc: &Document<'_>, shared: &Shared) {
    let remove: Vec<String> = shared.borrow().selected.iter().cloned().collect();
    if remove.is_empty() {
        return;
    }
    start_edit(doc, shared, Vec::new(), remove, None);
}

fn cancel_job(shared: &Shared) {
    if let Some(id) = shared.borrow().job.as_ref().map(|j| j.id.clone()) {
        ops::cancel(&id);
    }
}

fn finish_job(shared: &Shared) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        st.job = None;
        st.hwnd
    };
    wnd::kill_timer(hwnd, TIMER_TICK);
}

fn on_job_done(
    shared: &Shared,
    job_id: &str,
    status: &str,
    missing: &[zipmania_archive::MissingItem],
    missing_total: usize,
) {
    if shared.borrow().job.as_ref().map(|j| j.id != job_id).unwrap_or(true) {
        return;
    }
    finish_job(shared);
    with_doc(shared, |doc, sh| {
        let lang = sh.borrow().lang.clone();
        render_progress(doc, &sh.borrow());
        render_toolbar(doc, &sh.borrow());
        if status == "canceled" {
            show_result(doc, sh, "canceled", t("progress.canceled", &lang));
            return;
        }
        // 편집 성공은 목록에 바로 보인다, 빠진 항목이 있으면 그 요약 한 줄
        let lines = missing_log_lines(&lang, missing, missing_total, t("log.compressFailed", &lang));
        if let Some(first) = lines.first() {
            show_result(doc, sh, status, first);
        }
        reload_entries(sh);
    });
}

fn on_job_error(shared: &Shared, job_id: &str, code: &str, message: &str) {
    let is_rep = shared.borrow().rep.as_ref().map(|r| r.job_id.as_deref() == Some(job_id)).unwrap_or(false);
    if is_rep {
        on_report_error(shared, code, message);
        return;
    }
    if shared.borrow().job.as_ref().map(|j| j.id != job_id).unwrap_or(true) {
        return;
    }
    finish_job(shared);
    with_doc(shared, |doc, sh| {
        let lang = sh.borrow().lang.clone();
        render_progress(doc, &sh.borrow());
        render_toolbar(doc, &sh.borrow());
        // 이 작업은 편집뿐, 암호 창으로 받아 같은 편집을 다시
        if code == "password_required" || code == "wrong_password" {
            let archive = sh.borrow().archive.clone().unwrap_or_default();
            let err = (code == "wrong_password").then(|| t("errors.wrong_password", &lang).to_string());
            show_pw(doc, sh, PwMode::Edit, archive, err);
            return;
        }
        show_result(doc, sh, "error", &err_text(code, message, &lang));
    });
}

// ── 검사 다이얼로그(무결성, 보안) ─────────────────────────────

fn run_report(doc: &Document<'_>, shared: &Shared, mode: RepMode, password: Option<String>) {
    let (hwnd, archive, lang) = {
        let st = shared.borrow();
        if st.busy() || st.rep_running() {
            return;
        }
        (st.hwnd, st.archive.clone(), st.lang.clone())
    };
    let Some(archive) = archive else { return };
    shared.borrow_mut().rep = Some(Report {
        mode,
        job_id: None,
        done: false,
        percent: 0,
        current: String::new(),
        test: Vec::new(),
        scan: Vec::new(),
        error: None,
    });
    let started = match mode {
        RepMode::Test => ops::start_test(hwnd.0 as isize, archive, password),
        RepMode::Scan => ops::start_scan(hwnd.0 as isize, archive, password),
    };
    match started {
        Ok(id) => {
            if let Some(r) = shared.borrow_mut().rep.as_mut() {
                r.job_id = Some(id);
            }
        }
        Err(e) => {
            let fallback = t(if mode == RepMode::Test { "test.failed" } else { "scan.failed" }, &lang);
            let text = err_text(&e.code, &e.message, &lang);
            if let Some(r) = shared.borrow_mut().rep.as_mut() {
                r.done = true;
                r.error = Some(if text.is_empty() { fallback.to_string() } else { text });
            }
        }
    }
    shared.borrow_mut().rep_list.row_h = 0.0;
    render_report(doc, shared);
    render_toolbar(doc, &shared.borrow());
}

fn on_report(shared: &Shared, job_id: &str, test: Option<Vec<TestEntry>>, scan: Option<Vec<ScanEntry>>) {
    {
        let mut st = shared.borrow_mut();
        let Some(r) = st.rep.as_mut() else { return };
        if r.job_id.as_deref() != Some(job_id) {
            return;
        }
        r.done = true;
        r.job_id = None;
        r.error = None;
        if let Some(t) = test {
            r.test = t.into_iter().filter(|e| !e.is_dir).collect();
        }
        if let Some(s) = scan {
            r.scan = s;
        }
    }
    with_doc(shared, |doc, sh| {
        render_report(doc, sh);
        render_toolbar(doc, &sh.borrow());
    });
}

fn on_report_error(shared: &Shared, code: &str, message: &str) {
    let (mode, archive, lang) = {
        let mut st = shared.borrow_mut();
        let Some(r) = st.rep.as_mut() else { return };
        r.job_id = None;
        (r.mode, st.archive.clone().unwrap_or_default(), st.lang.clone())
    };
    with_doc(shared, |doc, sh| {
        if code == "password_required" || code == "wrong_password" {
            // 암호 창으로, 검사 창은 닫고 암호가 오면 다시 연다
            sh.borrow_mut().rep = None;
            render_report(doc, sh);
            let mode = if mode == RepMode::Test { PwMode::Test } else { PwMode::Scan };
            let err = (code == "wrong_password").then(|| t("errors.wrong_password", &lang).to_string());
            show_pw(doc, sh, mode, archive, err);
        } else {
            if let Some(r) = sh.borrow_mut().rep.as_mut() {
                r.done = true;
                r.error = Some(err_text(code, message, &lang));
            }
            render_report(doc, sh);
        }
        render_toolbar(doc, &sh.borrow());
    });
}

fn close_report(doc: &Document<'_>, shared: &Shared) {
    let job = shared.borrow_mut().rep.take().and_then(|r| r.job_id);
    if let Some(id) = job {
        ops::cancel(&id);
    }
    render_report(doc, shared);
    render_toolbar(doc, &shared.borrow());
}

fn render_report(doc: &Document<'_>, shared: &Shared) {
    let mut st = shared.borrow_mut();
    let lang = st.lang.clone();
    let Some(r) = st.rep.as_ref() else {
        dom::show(*doc, "rep-overlay", false);
        return;
    };
    dom::show(*doc, "rep-overlay", true);
    let is_test = r.mode == RepMode::Test;
    // 판정, 항목 수
    let (verdict, msg, chips): (&str, String, Vec<(String, &str)>) = if is_test {
        let total = r.test.len();
        let ok = r.test.iter().filter(|e| e.ok).count();
        let err = total - ok;
        let v = if r.error.is_some() || err > 0 {
            "error"
        } else if total == 0 {
            "empty"
        } else {
            "ok"
        };
        let m = if let Some(e) = &r.error {
            e.clone()
        } else if !r.done {
            format!("{} {}%", t("test.running", &lang), r.percent)
        } else {
            match v {
                "error" => tf("test.someBad", &lang, &[("count", &err.to_string())]),
                "empty" => t("test.empty", &lang).to_string(),
                _ => tf("test.allOk", &lang, &[("count", &total.to_string())]),
            }
        };
        (
            v,
            m,
            vec![
                (tf("test.sumTotal", &lang, &[("count", &total.to_string())]), ""),
                (tf("test.sumOk", &lang, &[("count", &ok.to_string())]), "ok"),
                (tf("test.sumError", &lang, &[("count", &err.to_string())]), "err"),
            ],
        )
    } else {
        let total = r.scan.len();
        let count = |s: &str| r.scan.iter().filter(|e| e.status == s).count();
        let (clean, malware, skipped, error) = (count("clean"), count("malware"), count("skipped"), count("error"));
        let unscanned = skipped + error;
        let v = if r.error.is_some() || malware > 0 {
            "threat"
        } else if unscanned > 0 {
            "incomplete"
        } else {
            "clean"
        };
        let m = if let Some(e) = &r.error {
            e.clone()
        } else if !r.done {
            format!("{} {}%", t("scan.running", &lang), r.percent)
        } else {
            match v {
                "threat" => tf("scan.threatFound", &lang, &[("count", &malware.to_string())]),
                "incomplete" => tf("scan.incomplete", &lang, &[("count", &unscanned.to_string())]),
                _ => t("scan.clean", &lang).to_string(),
            }
        };
        (
            v,
            m,
            vec![
                (tf("scan.sumTotal", &lang, &[("count", &total.to_string())]), ""),
                (tf("scan.sumClean", &lang, &[("count", &clean.to_string())]), "ok"),
                (tf("scan.sumMalware", &lang, &[("count", &malware.to_string())]), "err"),
                (tf("scan.sumSkipped", &lang, &[("count", &skipped.to_string())]), if skipped > 0 { "warn" } else { "" }),
                (tf("scan.sumError", &lang, &[("count", &error.to_string())]), if error > 0 { "warn" } else { "" }),
            ],
        )
    };
    let bad = matches!(verdict, "error" | "threat");
    let warn = matches!(verdict, "empty" | "incomplete");
    dom::set_text(*doc, "rep-title", t(if is_test { "test.title" } else { "scan.title" }, &lang));
    if let Some(s) = doc.get_element_by_id("rep-suffix") {
        let suffix = if !r.done {
            String::new()
        } else {
            let key = match (is_test, verdict) {
                (true, "error") => "test.titleError",
                (true, "empty") => "test.titleEmpty",
                (true, _) => "test.titleOk",
                (false, "threat") => "scan.titleThreat",
                (false, "incomplete") => "scan.titleIncomplete",
                (false, _) => "scan.titleOk",
            };
            format!(" - {}", t(key, &lang))
        };
        let _ = s.set_text_content(&suffix);
        s.class_list().set("err", bad);
        s.class_list().set("warn", warn);
    }
    dom::set_text(*doc, "rep-msg", &msg);
    if let Some(f) = doc.get_element_by_id("rep-fill") {
        let pct = if r.done { 100 } else { r.percent };
        let _ = f.set_attribute("style", &format!("width:{pct}%"));
        f.class_list().set("err", r.done && bad);
        f.class_list().set("warn", r.done && warn);
    }
    dom::show(*doc, "rep-cur", !r.done);
    dom::set_text(*doc, "rep-cur", &r.current);
    let show_table = r.done && r.error.is_none();
    dom::show(*doc, "rep-hint", show_table && !is_test);
    dom::show(*doc, "rep-table", show_table);
    if let Some(tw) = doc.get_element_by_id("rep-table") {
        tw.class_list().set("three", !is_test);
    }
    dom::set_text(*doc, "rep-h-st", t(if is_test { "test.colStatus" } else { "scan.colStatus" }, &lang));
    dom::set_text(*doc, "rep-h-name", t(if is_test { "test.colFile" } else { "scan.colFile" }, &lang));
    dom::set_text(*doc, "rep-h-a", t(if is_test { "test.colExpectedCrc" } else { "scan.colSize" }, &lang));
    dom::set_text(*doc, "rep-h-b", if is_test { t("test.colActualCrc", &lang) } else { "" });
    if let Some(sum) = doc.get_element_by_id("rep-sum") {
        for c in sum.children().collect::<Vec<_>>() {
            c.remove();
        }
        for (text, cls) in chips {
            if let Ok(s) = doc.create_element("span") {
                let _ = s.set_attribute("class", &format!("chip {cls}"));
                let _ = s.set_text_content(&text);
                let _ = sum.append_child(s);
            }
        }
    }
    let count = if show_table { if is_test { r.test.len() } else { r.scan.len() } } else { 0 };
    let State { rep_list, rep, .. } = &mut *st;
    let Some(r) = rep.as_ref() else { return };
    rep_list.fill(doc, count, |row, i| {
        let cells: Vec<Element> = row.children().filter(|c| !c.is_text()).collect();
        if cells.len() < 4 {
            return;
        }
        if is_test {
            let Some(e) = r.test.get(i) else { return };
            let _ = cells[0].set_attribute("class", if e.ok { "c-st ok" } else { "c-st err" });
            let _ = cells[0].set_text_content(t(if e.ok { "test.statusOk" } else { "test.statusError" }, &lang));
            let _ = cells[1].set_text_content(&e.path);
            let _ = cells[1].set_attribute("title", &e.path);
            let _ = cells[2].set_text_content(&crc_hex(e.expected_crc));
            let _ = cells[3].set_text_content(&crc_hex(e.actual_crc));
            row.class_list().set("bad", !e.ok);
        } else {
            let Some(e) = r.scan.get(i) else { return };
            let (cls, key) = match e.status.as_str() {
                "malware" => ("c-st err", "scan.statusMalware"),
                "skipped" => ("c-st dim", "scan.statusSkipped"),
                "error" => ("c-st warn", "scan.statusError"),
                _ => ("c-st ok", "scan.statusClean"),
            };
            let _ = cells[0].set_attribute("class", cls);
            let _ = cells[0].set_text_content(t(key, &lang));
            let _ = cells[1].set_text_content(&e.path);
            let _ = cells[1].set_attribute("title", &e.path);
            let _ = cells[2].set_text_content(&format_size(e.size));
            let _ = cells[3].set_text_content("");
            row.class_list().set("bad", e.status == "malware");
        }
    });
}

// ── 아카이브 파일 동작(메뉴) ─────────────────────────────────

fn open_extract(shared: &Shared, quick: Option<String>, all: bool) {
    let (hwnd, archive, selected, busy) = {
        let st = shared.borrow();
        (st.hwnd, st.archive.clone(), st.selected.iter().cloned().collect::<Vec<_>>(), st.busy())
    };
    let Some(archive) = archive else { return };
    if busy {
        return;
    }
    let ctx = ExtractContext {
        archive,
        selected: if all { Vec::new() } else { selected },
        auto_start: quick.is_some(),
        dest: quick,
        ..Default::default()
    };
    crate::screens::extract::open(ctx, Some(hwnd));
}

/// 기본 해제 대상 = 아카이브 폴더\아카이브명(확장자 제거)
fn default_extract_dest(archive: &str) -> String {
    let dir = parent_dir(archive);
    let mut name = file_name_of(archive);
    if let Some(dot) = name.rfind('.').filter(|d| *d > 0) {
        name.truncate(dot);
    }
    let sep = if archive.contains('\\') { "\\" } else { "/" };
    if dir.is_empty() { name } else { format!("{dir}{sep}{name}") }
}

fn delete_archive(doc: &Document<'_>, shared: &Shared) {
    let (hwnd, archive, lang, busy) = {
        let st = shared.borrow();
        (st.hwnd, st.archive.clone(), st.lang.clone(), st.busy())
    };
    let Some(archive) = archive else { return };
    if busy {
        return;
    }
    let name = file_name_of(&archive);
    let text = tf("ctx.deleteConfirm", &lang, &[("name", &name)]);
    if !wnd::confirm(hwnd, t("ctx.deleteArchive", &lang), &text, true) {
        return;
    }
    match std::fs::remove_file(&archive) {
        Ok(()) => {
            {
                let mut st = shared.borrow_mut();
                st.archive = None;
                st.entries.clear();
                st.rows.clear();
                st.tree.clear();
                st.current.clear();
                st.flat = false;
                st.selected.clear();
            }
            sync_title(shared);
            refresh_all(doc, shared);
            show_result(doc, shared, "ok", t("ctx.deleteDone", &lang));
        }
        Err(_) => show_result(doc, shared, "error", t("ctx.deleteFailed", &lang)),
    }
}

// ── 파일 연결 안내(메인 창) ─────────────────────────────────

/// 이번 실행에서 물어볼 확장자, 1회, 후보 = 사용자가 체크한 것(정한 적 없으면 전체), 첫 번째 우리 아닌 것
fn assoc_pick(shared: &Shared) {
    if !shared.borrow().is_main || !shared.borrow().assoc_ext.is_empty() {
        return;
    }
    let (s, trusted) = settings::load_checked();
    if !trusted || s.assoc_banner_dismissed {
        return;
    }
    let all: Vec<String> = crate::file_assoc::DEFAULT_ASSOC_EXTS.iter().map(|e| e.to_string()).collect();
    let chosen: Vec<String> =
        if s.file_assoc_initialized { all.into_iter().filter(|e| s.file_assoc.contains(e)).collect() } else { all };
    if chosen.is_empty() {
        return;
    }
    let status = crate::file_assoc::status(&chosen);
    for e in &chosen {
        if status.iter().any(|x| &x.ext == e && !x.ours) {
            let mut st = shared.borrow_mut();
            st.assoc_ext = e.clone();
            st.assoc_show = true;
            break;
        }
    }
    with_doc(shared, |doc, sh| render_assoc(doc, &sh.borrow()));
}

/// 고른 확장자의 소유 재확인, 다음 확장자로 넘어가지 않는다
fn assoc_refresh(shared: &Shared) {
    let ext = shared.borrow().assoc_ext.clone();
    if ext.is_empty() {
        return;
    }
    let (s, trusted) = settings::load_checked();
    let show = trusted
        && !s.assoc_banner_dismissed
        && crate::file_assoc::status(&[ext.clone()]).iter().any(|x| x.ext == ext && !x.ours);
    shared.borrow_mut().assoc_show = show;
}

/// [연결] 설정에 넣고 등록, 그래도 우리가 아니면 [기본 앱 선택] 창
fn assoc_connect(doc: &Document<'_>, shared: &Shared) {
    let (hwnd, ext, lang) = {
        let mut st = shared.borrow_mut();
        if st.assoc_working || st.assoc_ext.is_empty() {
            return;
        }
        st.assoc_working = true;
        (st.hwnd, st.assoc_ext.clone(), st.lang.clone())
    };
    render_assoc(doc, &shared.borrow());
    let (mut s, trusted) = settings::load_checked();
    if trusted {
        let mut has: HashSet<String> = s.file_assoc.iter().cloned().collect();
        has.insert(ext.clone());
        let exts: Vec<String> =
            crate::file_assoc::DEFAULT_ASSOC_EXTS.iter().filter(|e| has.contains(**e)).map(|e| e.to_string()).collect();
        s.file_assoc = exts.clone();
        s.file_assoc_initialized = true;
        if settings::save(&s).is_ok() {
            wnd::broadcast_settings(&s);
        }
        let _ = crate::file_assoc::sync(&exts, &lang);
        let after = crate::file_assoc::status(&[ext.clone()]);
        if !after.iter().any(|x| x.ext == ext && x.ours) {
            let anchor = match wnd::get(hwnd) {
                Some(w) => {
                    let rc = w.rect();
                    ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2)
                }
                None => (0, 0),
            };
            if crate::assoc_picker::show(&ext, anchor) {
                shared.borrow_mut().picker_opened = true;
            } else {
                let _ = fsdir::open_default_apps();
            }
        }
    }
    shared.borrow_mut().assoc_working = false;
    assoc_refresh(shared);
    render_assoc(doc, &shared.borrow());
}

fn assoc_dismiss(doc: &Document<'_>, shared: &Shared) {
    shared.borrow_mut().assoc_show = false;
    render_assoc(doc, &shared.borrow());
    let (mut s, trusted) = settings::load_checked();
    if trusted {
        s.assoc_banner_dismissed = true;
        if settings::save(&s).is_ok() {
            wnd::broadcast_settings(&s);
        }
    }
}

// ── 이벤트 연결 ─────────────────────────────────────────────

/// 리스너 안에서는 doc.get_element_by_id 만, wire 의 지역 클로저를 부르지 않는다
fn wire(doc: Document<'_>, shared: &Shared) {
    let el = |id: &str| doc.get_element_by_id(id);
    let hwnd = shared.borrow().hwnd;

    // 툴바, 빈 화면 버튼
    for id in ["tb-open", "empty-open"] {
        if let Some(b) = el(id) {
            let sh = shared.clone();
            b.on("click", move |_| {
                let lang = sh.borrow().lang.clone();
                let picked = crate::filedlg::pick_archive(
                    hwnd,
                    t("dialog.openArchive", &lang),
                    t("dialog.archiveFiles", &lang),
                    t("dialog.allFiles", &lang),
                );
                if let Some(p) = picked {
                    open_archive(&sh, p, None);
                }
            });
        }
    }
    for id in ["tb-new", "empty-new"] {
        if let Some(b) = el(id) {
            let sh = shared.clone();
            b.on("click", move |_| {
                if sh.borrow().busy() {
                    return;
                }
                crate::screens::compress::open(CompressLaunch::default(), Some(hwnd));
            });
        }
    }
    if let Some(b) = el("tb-extract") {
        let sh = shared.clone();
        b.on("click", move |_| open_extract(&sh, None, false));
    }
    if let Some(b) = el("tb-add") {
        let sh = shared.clone();
        b.on("click", move |_| add_files(&doc, &sh));
    }
    if let Some(b) = el("tb-remove") {
        let sh = shared.clone();
        b.on("click", move |_| remove_selected(&doc, &sh));
    }
    if let Some(b) = el("tb-test") {
        let sh = shared.clone();
        b.on("click", move |_| run_report(&doc, &sh, RepMode::Test, None));
    }
    if let Some(b) = el("tb-scan") {
        let sh = shared.clone();
        b.on("click", move |_| run_report(&doc, &sh, RepMode::Scan, None));
    }
    if let Some(b) = el("tb-flat") {
        let sh = shared.clone();
        b.on("click", move |_| toggle_flat(&doc, &sh));
    }
    // 이름 인코딩 바꾸기 → 그 아카이브에 기록 후 목록 다시 읽기 (D3.25)
    if let Some(sel) = el("st-enc") {
        let sh = shared.clone();
        sel.on("change", move |ev| {
            let id = ev.target().value();
            let archive = sh.borrow().archive.clone();
            if let Some(a) = archive {
                ops::set_name_encoding(&a, &id);
                reload_entries(&sh);
            }
        });
    }
    if let Some(b) = el("tb-settings") {
        b.on("click", move |_| {
            crate::screens::settings::open(Some(hwnd));
        });
    }
    // 알림, 결과, 토스트 닫기
    if let Some(b) = el("alert-close") {
        b.on("click", move |_| set_alert(&doc, None));
    }
    if let Some(b) = el("result-close") {
        b.on("click", move |_| dom::show(doc, "result", false));
    }
    if let Some(b) = el("toast-close") {
        let sh = shared.clone();
        b.on("click", move |_| hide_toast(&doc, &sh));
    }
    if let Some(b) = el("pg-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| cancel_job(&sh));
    }
    // 파일 연결 안내
    if let Some(b) = el("assoc-msg") {
        let sh = shared.clone();
        b.on("click", move |_| assoc_connect(&doc, &sh));
    }
    if let Some(b) = el("assoc-close") {
        let sh = shared.clone();
        b.on("click", move |_| assoc_dismiss(&doc, &sh));
    }
    // 정렬 헤더(리사이즈 손잡이는 제외)
    for (id, key) in [("h-name", SortKey::Name), ("h-size", SortKey::Size), ("h-date", SortKey::Date)] {
        if let Some(h) = el(id) {
            let sh = shared.clone();
            h.on("click", move |ev| {
                if ev.target().attribute("data-col").is_some() {
                    return;
                }
                set_sort(&doc, &sh, key);
            });
        }
    }
    if let Some(head) = el("head-row") {
        let sh = shared.clone();
        head.on("mousedown", move |ev| {
            if ev.button() != 0 {
                return;
            }
            let Some(col) = ev.target().attribute("data-col") else { return };
            let i = match col.as_str() {
                "name" => 0,
                "size" => 1,
                "packed" => 2,
                _ => 3,
            };
            ev.stop_propagation();
            let mut st = sh.borrow_mut();
            st.resizing = Some((i, ev.mouse().0, st.col_w[i]));
        });
    }
    // 폴더 트리
    if let Some(tree) = el("tree") {
        tree.on("scroll", move |_| {
            fit_tree(&doc);
            if let Some(t) = doc.get_element_by_id("tree") {
                snap_rows(t, tree_row_h(t));
            }
        });
        let sh = shared.clone();
        tree.on("click", move |ev| {
            let target = ev.target();
            let Some(i) = row_index_of(target) else { return };
            let on_chev = target.attribute("data-chev").is_some();
            let path = sh.borrow().tree.get(i).map(|r| r.path.clone());
            let Some(path) = path else { return };
            if on_chev {
                {
                    let mut st = sh.borrow_mut();
                    if !st.expanded.remove(&path) {
                        st.expanded.insert(path);
                    }
                    st.recompute_tree();
                }
                render_tree(&doc, &sh);
            } else {
                navigate_to(&doc, &sh, &path);
            }
        });
        let sh = shared.clone();
        tree.on("mousedown", move |ev| {
            sh.borrow_mut().tree_focus = true;
            if ev.button() != 2 {
                return;
            }
            let (mx, my) = ev.mouse();
            let Some(w) = wnd::get(hwnd) else { return };
            let (sx, sy) = w.client_to_screen(mx, my);
            let lang = sh.borrow().lang.clone();
            let items = [
                MenuItem::new(M_REVEAL, t("ctx.openContainingFolder", &lang), true),
                MenuItem::sep(),
                MenuItem::new(M_DELETE_ARCHIVE, t("ctx.deleteArchive", &lang), !sh.borrow().busy()),
            ];
            match w.popup_menu(sx, sy, &items) {
                Some(M_REVEAL) => {
                    if let Some(a) = sh.borrow().archive.clone() {
                        let _ = fsdir::reveal_file(&a);
                    }
                }
                Some(M_DELETE_ARCHIVE) => delete_archive(&doc, &sh),
                _ => {}
            }
        });
    }
    // 스플리터
    if let Some(g) = el("gutter") {
        let sh = shared.clone();
        g.on("mousedown", move |ev| {
            if ev.button() != 0 {
                return;
            }
            sh.borrow_mut().gutter_drag = true;
            if let Some(ws) = doc.get_element_by_id("workspace") {
                ws.class_list().add("dragging");
            }
        });
    }
    // 표 본문: 스크롤, 빈 영역 마퀴, 우클릭
    if let Some(files) = el("files") {
        let sh = shared.clone();
        files.on("scroll", move |_| {
            // 행 경계로 옮겼으면 그 scroll 이벤트가 이미 그렸다
            let list = sh.borrow().list;
            if list.snap(&doc) {
                return;
            }
            render_rows(&doc, &sh);
            sync_head(&doc, &sh.borrow());
        });
        let sh = shared.clone();
        files.on("mousedown", move |ev| {
            sh.borrow_mut().tree_focus = false;
            let target = ev.target();
            if row_index_of(target).is_some() {
                return;
            }
            if ev.button() == 2 {
                if sh.borrow().archive.is_some() {
                    set_selection(&sh, Vec::new());
                    after_selection_change(&doc, &sh);
                    let (mx, my) = ev.mouse();
                    show_list_menu(&doc, &sh, mx, my);
                }
                return;
            }
            if ev.button() != 0 || sh.borrow().rows.is_empty() {
                return;
            }
            let (mx, my) = ev.mouse();
            let Some((x, y)) = list_xy(&doc, mx, my) else { return };
            let ctrl = ev.mods() & mods::CTRL != 0;
            {
                let mut st = sh.borrow_mut();
                let base = if ctrl { st.selected.iter().cloned().collect() } else { Vec::new() };
                if !ctrl {
                    st.selected.clear();
                }
                st.marquee = Some(Marquee { sx: x, sy: y, base });
            }
            after_selection_change(&doc, &sh);
        });
    }
    // 행: 선택, 더블클릭, 우클릭, 드래그 시작
    if let Some(pool) = el("vrows") {
        let sh = shared.clone();
        pool.on("mousedown", move |ev| {
            sh.borrow_mut().tree_focus = false;
            let Some(idx) = row_index_of(ev.target()) else { return };
            let (mx, my) = ev.mouse();
            if ev.button() == 2 {
                let path = sh.borrow().rows.get(idx).map(|r| r.path.clone());
                let Some(path) = path else { return };
                if !sh.borrow().selected.contains(&path) {
                    set_selection(&sh, [path]);
                    after_selection_change(&doc, &sh);
                }
                show_list_menu(&doc, &sh, mx, my);
                return;
            }
            if ev.button() != 0 {
                return;
            }
            ev.stop_propagation();
            let m = ev.mods();
            let path = sh.borrow().rows.get(idx).map(|r| r.path.clone());
            let Some(path) = path else { return };
            {
                let mut st = sh.borrow_mut();
                st.pending_single = None;
                st.drag_start = Some((mx, my, idx));
            }
            if m & mods::SHIFT != 0 {
                select_range(&sh, idx);
            } else if m & mods::CTRL != 0 {
                let mut st = sh.borrow_mut();
                if !st.selected.remove(&path) {
                    st.selected.insert(path);
                }
                st.anchor = Some(idx);
                st.cursor = Some(idx);
            } else if sh.borrow().selected.contains(&path) && sh.borrow().selected.len() > 1 {
                // 이미 다중 선택된 행, 드래그 대비 유지, 드래그 없이 떼면 이 행 하나로
                let mut st = sh.borrow_mut();
                st.pending_single = Some(path);
                st.anchor = Some(idx);
                st.cursor = Some(idx);
            } else {
                let mut st = sh.borrow_mut();
                st.selected = HashSet::from([path]);
                st.anchor = Some(idx);
                st.cursor = Some(idx);
            }
            after_selection_change(&doc, &sh);
        });
        let sh = shared.clone();
        pool.on("dblclick", move |ev| {
            if let Some(idx) = row_index_of(ev.target()) {
                activate_row(&doc, &sh, idx);
            }
        });
    }
    // 창 전체: 드래그 진행/종료, 키보드
    {
        let sh = shared.clone();
        doc.body().on("mousemove", move |ev| {
            let (mx, my) = ev.mouse();
            // 스플리터
            if sh.borrow().gutter_drag {
                let Some(ws) = doc.get_element_by_id("workspace") else { return };
                let rc = ws.bounding_rect();
                let mut w = if ui::doc_rtl(&doc) { rc.x + rc.w - mx } else { mx - rc.x };
                let max = (rc.w - RIGHT_MIN).max(LEFT_MIN);
                w = w.clamp(LEFT_MIN, max);
                sh.borrow_mut().left_width = w;
                if let Some(lp) = doc.get_element_by_id("left-pane") {
                    let _ = lp.set_attribute("style", &format!("width:{w}px"));
                }
                render_rows(&doc, &sh);
                return;
            }
            // 컬럼 너비
            let resizing = sh.borrow().resizing;
            if let Some((i, sx, sw)) = resizing {
                let d = if ui::doc_rtl(&doc) { sx - mx } else { mx - sx };
                let w = (sw + d).max(COL_MIN[i]).round();
                sh.borrow_mut().col_w[i] = w;
                render_rows(&doc, &sh);
                sync_head(&doc, &sh.borrow());
                return;
            }
            // 마퀴
            let has_marquee = sh.borrow().marquee.is_some();
            if has_marquee {
                let Some((x, y)) = list_xy(&doc, mx, my) else { return };
                let (left, top, w, h, first, last, base) = {
                    let st = sh.borrow();
                    let m = st.marquee.as_ref().unwrap();
                    let left = m.sx.min(x);
                    let top = m.sy.min(y);
                    let w = (x - m.sx).abs();
                    let h = (y - m.sy).abs();
                    let first = st.list.index_at(top).unwrap_or(0);
                    let last = st.list.index_at(top + h).unwrap_or(0).min(st.rows.len().saturating_sub(1));
                    (left, top, w, h, first, last, m.base.clone())
                };
                if let Some(mq) = doc.get_element_by_id("marquee") {
                    let _ = mq.set_attribute("style", &format!("left:{left}px;top:{top}px;width:{w}px;height:{h}px"));
                    dom::show_el(mq, true);
                }
                {
                    let mut st = sh.borrow_mut();
                    let mut set: HashSet<String> = base.into_iter().collect();
                    if !st.rows.is_empty() {
                        for j in first..=last {
                            if let Some(r) = st.rows.get(j) {
                                set.insert(r.path.clone());
                            }
                        }
                    }
                    st.selected = set;
                }
                after_selection_change(&doc, &sh);
                return;
            }
            // 행 드래그 → 셸 드래그(임계 거리 뒤)
            let start = sh.borrow().drag_start;
            if let Some((sx, sy, idx)) = start {
                if (mx - sx).abs() < DRAG_THRESHOLD && (my - sy).abs() < DRAG_THRESHOLD {
                    return;
                }
                sh.borrow_mut().drag_start = None;
                sh.borrow_mut().pending_single = None;
                let (archive, paths, items, lang) = {
                    let st = sh.borrow();
                    let Some(row) = st.rows.get(idx) else { return };
                    let mut targets: Vec<String> =
                        st.rows.iter().filter(|r| st.selected.contains(&r.path)).map(|r| r.path.clone()).collect();
                    if !targets.iter().any(|p| p == &row.path) {
                        targets = vec![row.path.clone()];
                    }
                    // 항목은 이미 읽어 둔 목록에서, 드래그마다 다시 읽지 않는다
                    let items = shelldrag::resolve_items(&st.entries, &targets);
                    (st.archive.clone().unwrap_or_default(), targets, items, st.lang.clone())
                };
                if archive.is_empty() {
                    return;
                }
                let out = shelldrag::begin(&archive, items, drop_extractor(hwnd, archive.clone(), paths));
                // DoDragDrop 이 버튼 뗌을 삼킨다, 뷰의 눌림 상태를 풀어 준다
                if let Some(w) = wnd::get(hwnd) {
                    w.release_mouse();
                }
                if let Err(e) = out {
                    let text = err_text(&e.code, &e.message, &lang);
                    show_result(&doc, &sh, "error", &text);
                }
            }
        });
        let sh = shared.clone();
        doc.body().on("mouseup", move |_| {
            let (single, was_drag, was_marquee) = {
                let mut st = sh.borrow_mut();
                let d = st.gutter_drag || st.resizing.is_some();
                st.gutter_drag = false;
                st.resizing = None;
                st.drag_start = None;
                (st.pending_single.take(), d, st.marquee.take().is_some())
            };
            if was_drag {
                if let Some(ws) = doc.get_element_by_id("workspace") {
                    ws.class_list().remove("dragging");
                }
            }
            if was_marquee {
                dom::show(doc, "marquee", false);
            }
            if let Some(path) = single {
                set_selection(&sh, [path]);
                after_selection_change(&doc, &sh);
            }
        });
        let sh = shared.clone();
        doc.body().on("keydown", move |ev| {
            let code = ev.key_code();
            let m = ev.mods();
            // 검사 창: Enter/Escape 닫기
            if sh.borrow().rep.is_some() {
                if code == key::ENTER || code == key::ESCAPE {
                    close_report(&doc, &sh);
                }
                return;
            }
            // 암호 창은 입력 상자가 처리
            if sh.borrow().pw_pending.is_some() {
                return;
            }
            // 입력 상자에 포커스가 있으면 목록 키가 아니다
            if doc.active_element().map(|e| e.tag_name().eq_ignore_ascii_case("input")).unwrap_or(false) {
                return;
            }
            if sh.borrow().archive.is_none() {
                return;
            }
            if code == key::TAB && m & (mods::CTRL | mods::ALT) == 0 {
                ev.prevent_default();
                let mut st = sh.borrow_mut();
                st.tree_focus = !st.tree_focus;
                return;
            }
            if sh.borrow().tree_focus {
                if tree_key(&doc, &sh, code) {
                    ev.prevent_default();
                }
                return;
            }
            if m & mods::CTRL != 0 && code == 'A' as u32 {
                ev.prevent_default();
                select_all(&doc, &sh);
                return;
            }
            let (total, cursor, page) = {
                let st = sh.borrow();
                let cur = st.cursor.filter(|c| *c < st.rows.len()).or_else(|| {
                    st.rows.iter().position(|r| st.selected.contains(&r.path))
                });
                (st.rows.len(), cur, st.list.page_size(&doc))
            };
            if total == 0 {
                return;
            }
            let ext = m & mods::SHIFT != 0;
            let next = match code {
                key::DOWN => Some(cursor.map(|c| (c + 1).min(total - 1)).unwrap_or(0)),
                key::UP => Some(cursor.map(|c| c.saturating_sub(1)).unwrap_or(0)),
                key::PAGE_DOWN => Some(cursor.map(|c| (c + page).min(total - 1)).unwrap_or(0)),
                key::PAGE_UP => Some(cursor.map(|c| c.saturating_sub(page)).unwrap_or(0)),
                key::HOME => Some(0),
                key::END => Some(total - 1),
                key::ENTER => {
                    if let Some(c) = cursor {
                        activate_row(&doc, &sh, c);
                    }
                    None
                }
                _ => None,
            };
            if let Some(i) = next {
                ev.prevent_default();
                move_to(&doc, &sh, i, ext);
            }
        });
    }
    // 암호 창
    if let Some(input) = el("pw-input") {
        let sh = shared.clone();
        input.on("keydown", move |ev| {
            // body 의 키 처리로 번지지 않게(막 연 검사 창을 같은 Enter 가 닫는다)
            if ev.key_code() == key::ENTER {
                ev.stop_propagation();
                submit_password(&doc, &sh);
            } else if ev.key_code() == key::ESCAPE {
                ev.stop_propagation();
                close_pw(&doc, &sh);
            }
        });
        let sh = shared.clone();
        input.on("input", move |_| render_pw(&doc, &sh.borrow()));
    }
    if let Some(b) = el("pw-ok") {
        let sh = shared.clone();
        b.on("click", move |_| submit_password(&doc, &sh));
    }
    if let Some(b) = el("pw-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| close_pw(&doc, &sh));
    }
    if let Some(o) = el("pw-overlay") {
        let sh = shared.clone();
        o.on("mousedown", move |ev| {
            if ev.target().id().as_deref() == Some("pw-overlay") {
                close_pw(&doc, &sh);
            }
        });
    }
    // 검사 창
    for id in ["rep-ok", "rep-x"] {
        if let Some(b) = el(id) {
            let sh = shared.clone();
            b.on("click", move |_| close_report(&doc, &sh));
        }
    }
    if let Some(o) = el("rep-overlay") {
        let sh = shared.clone();
        o.on("mousedown", move |ev| {
            if ev.target().id().as_deref() == Some("rep-overlay") {
                close_report(&doc, &sh);
            }
        });
    }
    if let Some(body) = el("rep-body") {
        let sh = shared.clone();
        body.on("scroll", move |_| {
            let list = sh.borrow().rep_list;
            if !list.snap(&doc) {
                render_report(&doc, &sh);
            }
        });
    }
}

/// 파일 목록 메뉴(행, 빈 영역 공용), 대상 = 현재 선택
fn show_list_menu(doc: &Document<'_>, shared: &Shared, mx: f32, my: f32) {
    let hwnd = shared.borrow().hwnd;
    let Some(w) = wnd::get(hwnd) else { return };
    let (sx, sy) = w.client_to_screen(mx, my);
    let (lang, has_sel, run_path, editable, total, archive) = {
        let st = shared.borrow();
        let run = if st.selected.len() == 1 {
            let p = st.selected.iter().next().cloned().unwrap_or_default();
            st.rows.iter().find(|r| r.path == p && !r.is_dir).map(|r| r.path.clone())
        } else {
            None
        };
        (
            st.lang.clone(),
            !st.selected.is_empty(),
            run,
            st.can_edit() && !st.busy(),
            st.rows.len(),
            st.archive.clone().unwrap_or_default(),
        )
    };
    let items = [
        MenuItem::new(M_EXTRACT, t("ctx.extract", &lang), true),
        MenuItem::new(M_EXTRACT_SEL, t("ctx.extractSelected", &lang), has_sel),
        MenuItem::new(M_EXTRACT_HERE, t("ctx.extractAllHere", &lang), true),
        MenuItem::sep(),
        MenuItem::new(M_RUN, t("ctx.runFile", &lang), run_path.is_some()),
        MenuItem::new(M_ADD, t("ctx.addFiles", &lang), editable),
        MenuItem::new(M_DELETE_SEL, t("ctx.deleteSelected", &lang), editable && has_sel),
        MenuItem::new(M_SELECT_ALL, t("ctx.selectAll", &lang), total > 0),
    ];
    match w.popup_menu(sx, sy, &items) {
        Some(M_EXTRACT) => open_extract(shared, None, false),
        Some(M_EXTRACT_SEL) => open_extract(shared, Some(default_extract_dest(&archive)), false),
        Some(M_EXTRACT_HERE) => open_extract(shared, Some(parent_dir(&archive)), true),
        Some(M_RUN) => {
            if let Some(p) = run_path {
                open_inner_entry(shared, p, None);
            }
        }
        Some(M_ADD) => add_files(doc, shared),
        Some(M_DELETE_SEL) => remove_selected(doc, shared),
        Some(M_SELECT_ALL) => select_all(doc, shared),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(path: &str, is_dir: bool, size: u64) -> ArchiveEntry {
        ArchiveEntry {
            path: path.into(),
            size,
            packed_size: size / 2,
            modified: "2026-01-01 00:00:00".into(),
            is_dir,
            crc: None,
        }
    }

    /// 직속 자식만, 중간 폴더는 경로에서 유도, 명시 폴더 메타가 유도 폴더를 덮는다
    #[test]
    fn 직속_자식과_유도_폴더() {
        let all = vec![e("a/b/c.txt", false, 10), e("a/x.txt", false, 5), e("a", true, 0), e("top.txt", false, 1)];
        let root = children_of(&all, "");
        let names: Vec<&str> = root.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a", "top.txt"]);
        assert!(root[0].is_dir);
        let a = children_of(&all, "a");
        let names: Vec<&str> = a.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["b", "x.txt"]);
        assert_eq!(a[0].path, "a/b");
        assert_eq!(flat_rows(&all).len(), 3);
    }

    /// 폴더 우선, 이름 보조 정렬은 방향과 무관
    #[test]
    fn 정렬은_폴더_우선() {
        let rows = children_of(&[e("b.txt", false, 5), e("a.txt", false, 5), e("d", true, 0), e("c.txt", false, 1)], "");
        let by_size = sort_rows(rows.clone(), SortKey::Size, false);
        let names: Vec<&str> = by_size.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["d", "a.txt", "b.txt", "c.txt"]);
        let by_name = sort_rows(rows, SortKey::Name, false);
        let names: Vec<&str> = by_name.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["d", "c.txt", "b.txt", "a.txt"]);
    }

    /// 트리 행은 펼친 폴더의 자식만, 루트는 항상
    #[test]
    fn 트리_행과_펼침() {
        let all = vec![e("a/b/c.txt", false, 1), e("a/d.txt", false, 1), e("z/y.txt", false, 1)];
        let folders = folder_paths(&all);
        assert_eq!(folders, vec!["a", "a/b", "z"]);
        let mut exp = HashSet::from([String::new()]);
        let rows = tree_rows("arc.zip", &folders, &exp);
        let names: Vec<(&str, usize)> = rows.iter().map(|r| (r.name.as_str(), r.depth)).collect();
        assert_eq!(names, vec![("arc.zip", 0), ("a", 1), ("z", 1)]);
        assert!(rows[1].has_children && !rows[2].has_children);
        exp.insert("a".into());
        let rows = tree_rows("arc.zip", &folders, &exp);
        assert_eq!(rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), vec!["", "a", "a/b", "z"]);
    }

    #[test]
    fn 경로_헬퍼() {
        assert_eq!(ext_of(r"C:\a\b.TAR.GZ"), "gz");
        assert_eq!(ext_of("noext"), "");
        assert_eq!(ext_of(".hidden"), "");
        assert_eq!(default_extract_dest(r"D:\docs\backup.7z"), r"D:\docs\backup");
        assert_eq!(format_modified("2026-01-02 03:04:05.1234567"), "2026-01-02 03:04:05");
        assert_eq!(format_modified(""), "—");
        assert_eq!(crc_hex(Some(0xABC)), "00000ABC");
        assert!(is_image_path("a/b/c.PNG") && !is_image_path("a.txt"));
    }
}
