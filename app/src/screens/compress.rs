//! 압축 창, 입력 목록 + 아카이브 설정 폼 → create → 진행/완료(jobview), 각각 압축 = 배치
//! 요청(CompressLaunch)은 큐로 쌓고 한가할 때 하나씩(합치지 않음), 독립 요청은 폼이 비어 있을 때만 (D3.5)
//! 압축 후 검사/원본 삭제는 post 한 곳(단일, 배치 공용), 원본 삭제는 ok + 검사 통과일 때만

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use kilhoui::{mods, Document, Element};
use klib_dom as dom;
use crate::wnd::{HWND, LPARAM, WPARAM};

use crate::jobs::{self, JobEvent, JOBS, WM_JOB};
use crate::models::{CompressBatchItem, CompressLaunch};
use crate::screens::jobview::{JobView, Phase};
use crate::settings;
use crate::text::{err_text, format_size, missing_log_lines, t, tf};
use crate::update::language_from;
use crate::wnd::Window;
use crate::{cmdline, filedlg, fsdir, ops, paths, ui, wnd};

const CLASS: &str = "ZipManiaCompress";
/// 폼/진행 화면 창 크기(CSS px)
const FORM_SIZE: (i32, i32) = (680, 620);
const JOB_SIZE: (i32, i32) = (480, 440);
const FORM_MIN: (i32, i32) = (560, 480);
const TIMER_TICK: usize = 1;
/// 분할 셀렉트의 [직접 입력] 값, 0 = 분할 없음, 양수 = 바이트
const SPLIT_CUSTOM: i64 = -1;
const LEVELS: [u8; 5] = [0, 1, 5, 7, 9];
const FORMATS: [&str; 3] = ["7z", "zip", "tar"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Form,
    Job,
}

/// 압축 후 처리가 끝난 뒤 갈 곳
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostThen {
    Single,
    Batch,
}

/// 목록 한 줄의 메타, scanned = 폴더 집계(개수, 합계), 집계 전 None
#[derive(Debug, Clone)]
struct RowInfo {
    size: u64,
    is_dir: bool,
    scanned: Option<(usize, u64)>,
}

/// 명령줄에서 온 옵션(c ...), 자동 시작 요청에만 싣는다
#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    level: Option<u8>,
    password: Option<String>,
    volume: Option<u64>,
    verify: bool,
    delete_sources: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Form,
    Auto,
    Batch,
}

/// 요청 하나의 처리 계획
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    reset: bool,
    mode: Mode,
    paths: Vec<String>,
    batch: Vec<CompressBatchItem>,
    format: Option<String>,
    output: Option<String>,
    options: Option<Options>,
}

/// 요청을 지금 어떻게 다루나, Hold = 독립 요청인데 폼에 미처리 입력(큐에 둔다)
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Ignore,
    Hold,
    Apply(Plan),
}

struct State {
    hwnd: HWND,
    lang: String,
    // 폼
    inputs: Vec<String>,
    info: HashMap<String, RowInfo>,
    icons: HashSet<String>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    output: String,
    output_suggested: bool,
    format: String,
    level: u8,
    password: String,
    encrypt_names: bool,
    zip_aes: bool,
    show_pw: bool,
    volume_choice: i64,
    volume_text: String,
    verify_after: bool,
    delete_after: bool,
    each_mode: bool,
    auto_close: bool,
    open_after: bool,
    low_priority: bool,
    // 배치
    batch: Vec<CompressBatchItem>,
    batch_index: usize,
    batch_issue: bool,
    batch_mode: bool,
    // 진행
    screen: Screen,
    job: JobView,
    job_id: Option<String>,
    starting: bool,
    finishing: bool,
    centered_once: bool,
    done_target: String,
    done_inputs: Vec<String>,
    done_password: String,
    post_then: Option<PostThen>,
    // 미뤄 둔 것
    pending: VecDeque<CompressLaunch>,
    dropped_while_busy: Vec<String>,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static OPEN: RefCell<Option<(HWND, Shared)>> = const { RefCell::new(None) };
}

impl State {
    fn busy(&self) -> bool {
        self.starting
            || self.finishing
            || self.post_then.is_some()
            || self.screen == Screen::Job && self.job.phase == Phase::Running
    }

    /// 폼에 아직 시작하지 않은 입력, 독립 요청이 지우면 안 되는 대상
    fn form_dirty(&self) -> bool {
        self.screen == Screen::Form && !self.inputs.is_empty()
    }

    fn supports_password(&self) -> bool {
        self.format != "tar"
    }

    fn supports_encrypt_names(&self) -> bool {
        self.format == "7z"
    }

    fn supports_zip_aes(&self) -> bool {
        self.format == "zip"
    }

    /// zip 은 7z 엔진 제약으로 비ASCII 암호 거부
    fn zip_non_ascii_pw(&self) -> bool {
        self.format == "zip" && !self.password.is_empty() && !self.password.is_ascii()
    }

    fn password_set(&self) -> bool {
        self.supports_password() && !self.password.is_empty() && !self.zip_non_ascii_pw()
    }

    /// 요청에 실을 분할 크기, 0 = 없음, None = 직접 입력이 비었거나 틀림(시작 불가)
    fn volume_bytes(&self) -> Option<u64> {
        if self.volume_choice == SPLIT_CUSTOM {
            cmdline::parse_size(&self.volume_text).ok()
        } else {
            Some(self.volume_choice.max(0) as u64)
        }
    }

    /// 값의 문제(이 폼으로 압축할 수 있나), 타이밍은 busy 가 따로 본다
    fn can_run(&self) -> bool {
        !self.inputs.is_empty() && (self.each_mode || !self.output.is_empty()) && !self.zip_non_ascii_pw() && self.volume_bytes().is_some()
    }

    fn effective_password(&self) -> String {
        if self.supports_password() { self.password.clone() } else { String::new() }
    }

    fn start_hint(&self) -> &'static str {
        if self.inputs.is_empty() {
            t("compress.hintAddFiles", &self.lang)
        } else if !self.each_mode && self.output.is_empty() {
            t("compress.hintOutput", &self.lang)
        } else if self.zip_non_ascii_pw() {
            t("compress.hintZipPw", &self.lang)
        } else {
            ""
        }
    }

    fn done_folder(&self) -> String {
        parent_dir(&self.done_target)
    }
}

// ── 요청 계획(순수 함수) ───────────────────────────────────

/// 독립 작업인가(자기 출력, 배치 보유), 그렇다면 폼을 통째로 되돌리고 시작
fn is_standalone(l: &CompressLaunch) -> bool {
    !l.batch.is_empty() || (l.auto_start && l.output.as_deref().is_some_and(|o| !o.is_empty()) && !l.inputs.is_empty())
}

/// 요청에 실린 명령줄 옵션, 하나도 없으면 None
fn launch_options(l: &CompressLaunch) -> Option<Options> {
    let password = l.password.clone().filter(|p| !p.is_empty());
    let volume = l.volume.filter(|v| *v > 0);
    if l.level.is_none() && password.is_none() && volume.is_none() && !l.verify && !l.delete_sources {
        return None;
    }
    Some(Options { level: l.level, password, volume, verify: l.verify, delete_sources: l.delete_sources })
}

/// 요청 하나의 계획, form_dirty = 폼에 미처리 입력, done = 완료 화면
fn plan_launch(form_dirty: bool, done: bool, l: &CompressLaunch) -> Action {
    if l.inputs.is_empty() && l.batch.is_empty() {
        return Action::Ignore;
    }
    let standalone = is_standalone(l);
    if standalone && form_dirty {
        return Action::Hold;
    }
    Action::Apply(Plan {
        reset: standalone || done,
        mode: if !l.batch.is_empty() {
            Mode::Batch
        } else if standalone {
            Mode::Auto
        } else {
            Mode::Form
        },
        paths: l.inputs.clone(),
        batch: l.batch.clone(),
        format: l.format.clone().filter(|f| !f.is_empty()),
        output: l.output.clone().filter(|o| !o.is_empty()),
        options: if standalone { launch_options(l) } else { None },
    })
}

// ── 열기 ──────────────────────────────────────────────────

/// 열기, 이미 열려 있으면 그 창의 큐에(작업 중이면 끝난 뒤)
pub fn open(launch: CompressLaunch, owner: Option<HWND>) -> HWND {
    if let Some((h, shared)) = OPEN.with(|o| o.borrow().clone()) {
        if let Some(w) = wnd::get(h) {
            w.focus();
        }
        request(&shared, launch);
        return h;
    }
    let s = settings::load();
    let lang = language_from(&s.language);
    let shared: Shared = Rc::new(RefCell::new(State {
        hwnd: HWND::default(),
        lang: lang.clone(),
        inputs: Vec::new(),
        info: HashMap::new(),
        icons: HashSet::new(),
        selected: HashSet::new(),
        anchor: None,
        output: String::new(),
        output_suggested: false,
        format: "zip".into(),
        level: 5,
        password: String::new(),
        encrypt_names: false,
        zip_aes: false,
        show_pw: false,
        volume_choice: 0,
        volume_text: String::new(),
        verify_after: false,
        delete_after: false,
        each_mode: false,
        auto_close: s.compress_auto_close,
        open_after: s.compress_open_folder,
        low_priority: s.low_priority,
        batch: Vec::new(),
        batch_index: 0,
        batch_issue: false,
        batch_mode: false,
        screen: Screen::Form,
        job: JobView::default(),
        job_id: None,
        starting: false,
        finishing: false,
        centered_once: false,
        done_target: String::new(),
        done_inputs: Vec::new(),
        done_password: String::new(),
        post_then: None,
        pending: VecDeque::new(),
        dropped_while_busy: Vec::new(),
    }));
    let title = t("compress.windowTitle", &lang).to_string();
    let win = wnd::create(
        &wnd::Spec {
            class: CLASS,
            title: &title,
            width: FORM_SIZE.0,
            height: FORM_SIZE.1,
            min_width: FORM_MIN.0,
            min_height: FORM_MIN.1,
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
    win.accept_files();
    render(&win, &shared);
    shared.borrow_mut().pending.push_back(launch);
    poke(&shared);
    win.show();
    hwnd
}

/// 창이 열린 상태의 새 요청, 큐 뒤에 붙이고 한가하면 곧바로
fn request(shared: &Shared, launch: CompressLaunch) {
    shared.borrow_mut().pending.push_back(launch);
    poke(shared);
}

/// 한가해졌을 때 할 일, 진행 중 떨어진 파일 → 목록, 큐의 요청을 하나씩(시작하면 busy 로 멈춘다)
fn poke(shared: &Shared) {
    if shared.borrow().busy() {
        return;
    }
    let dropped = std::mem::take(&mut shared.borrow_mut().dropped_while_busy);
    if !dropped.is_empty() {
        add_inputs(shared, dropped);
    }
    loop {
        let (busy, dirty, done, front) = {
            let st = shared.borrow();
            (st.busy(), st.form_dirty(), st.screen == Screen::Job && st.job.phase == Phase::Done, st.pending.front().cloned())
        };
        if busy {
            return;
        }
        let Some(launch) = front else { return };
        match plan_launch(dirty, done, &launch) {
            Action::Ignore => {
                shared.borrow_mut().pending.pop_front();
            }
            Action::Hold => return,
            Action::Apply(plan) => {
                shared.borrow_mut().pending.pop_front();
                run_plan(shared, plan);
            }
        }
    }
}

/// 계획 실행, 배치 아닌 요청은 앞 배치의 흔적을 지운다(남기면 첫 항목만 압축)
fn run_plan(shared: &Shared, plan: Plan) {
    if plan.reset {
        reset_form(shared);
    }
    {
        let mut st = shared.borrow_mut();
        if let Some(f) = &plan.format {
            if FORMATS.contains(&f.as_str()) {
                st.format = f.clone();
            }
        }
        st.batch_issue = false;
        if plan.mode == Mode::Batch {
            st.batch_mode = true;
            st.batch = plan.batch.clone();
            st.batch_index = 0;
            st.output_suggested = true;
        } else {
            st.batch_mode = false;
            st.batch.clear();
            st.batch_index = 0;
        }
        if plan.mode == Mode::Auto {
            st.output = plan.output.clone().unwrap_or_default();
            st.output_suggested = true;
        }
        if let Some(o) = &plan.options {
            if let Some(l) = o.level {
                st.level = *LEVELS.iter().min_by_key(|v| (**v as i32 - l as i32).abs()).unwrap_or(&5);
            }
            if let Some(p) = &o.password {
                st.password = p.clone();
                st.show_pw = true;
            }
            if let Some(v) = o.volume {
                let preset = [10u64 << 20, 25 << 20, 100 << 20, 700 << 20, 1 << 30, 4 << 30].contains(&v);
                st.volume_choice = if preset { v as i64 } else { SPLIT_CUSTOM };
                st.volume_text = if preset { String::new() } else { v.to_string() };
            }
            st.verify_after = o.verify;
            st.delete_after = o.delete_sources;
        }
    }
    add_inputs(shared, plan.paths);
    match plan.mode {
        Mode::Batch => {
            shared.borrow_mut().job.reset();
            run_compress_item(shared);
        }
        Mode::Auto => {
            start(shared, true);
        }
        Mode::Form => {}
    }
}

/// 폼을 새 작업 기준으로(입력, 출력, 옵션 미승계), 진행 화면이었으면 폼 크기로 복원
fn reset_form(shared: &Shared) {
    let (hwnd, was_job) = {
        let mut st = shared.borrow_mut();
        let was_job = st.screen != Screen::Form;
        st.screen = Screen::Form;
        st.job.reset();
        st.job.phase = Phase::Running;
        st.job_id = None;
        st.starting = false;
        st.post_then = None;
        st.inputs.clear();
        st.info.clear();
        st.selected.clear();
        st.anchor = None;
        st.output.clear();
        st.output_suggested = false;
        st.format = "zip".into();
        st.level = 5;
        st.password.clear();
        st.encrypt_names = false;
        st.zip_aes = false;
        st.each_mode = false;
        st.show_pw = false;
        st.volume_choice = 0;
        st.volume_text.clear();
        st.verify_after = false;
        st.delete_after = false;
        (st.hwnd, was_job)
    };
    if let Some(w) = wnd::get(hwnd) {
        if was_job {
            shared.borrow_mut().centered_once = false;
            w.min_size.set(FORM_MIN);
            w.resize_to(FORM_SIZE.0, FORM_SIZE.1);
        }
        set_form_error(shared, "");
        render_rows(&w.view.document(), shared);
        sync_form(&w.view.document(), &shared.borrow());
        sync_screen(&w, shared);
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
        let hwnd = win.hwnd.0 as isize;
        jobs::discard(hwnd);
        let (job_id, leftover) = {
            let mut st = self.state.borrow_mut();
            (st.job_id.take(), st.pending.drain(..).collect::<Vec<_>>())
        };
        JOBS.retire_session(&hwnd.to_string());
        wnd::kill_timer(win.hwnd, TIMER_TICK);
        OPEN.with(|o| *o.borrow_mut() = None);
        // 아무도 들고 있지 않은 요청이 남으면 새 창, 앞 작업이 물러난 뒤에(곧바로 열면 job_busy)
        if !leftover.is_empty() {
            if job_id.is_some() {
                JOBS.wait_session_retired(&hwnd.to_string(), Duration::from_secs(5));
            }
            for l in leftover {
                open(l, None);
            }
        }
    }

    fn settings_changed(&self, win: &Window, s: &settings::Settings) {
        ui::apply_theme(&win.view, &ui::COMPRESS, ui::theme(&s.theme));
        self.state.borrow_mut().low_priority = s.low_priority;
        for id in ["low-form", "low-job"] {
            dom::set_checked(win.view.document(), id, s.low_priority);
        }
    }

    fn files_dropped(&self, _win: &Window, paths: Vec<String>) {
        if self.state.borrow().busy() {
            self.state.borrow_mut().dropped_while_busy.extend(paths);
        } else {
            add_inputs(&self.state, paths);
        }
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
                    format!("{}: {}", t("progress.compressing", &st.lang), p.current_file)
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
        JobEvent::Verified { archive, error } => {
            let expected = {
                let st = shared.borrow();
                st.post_then.is_some() && st.done_target == archive
            };
            if expected {
                on_verified(shared, error);
            }
        }
        JobEvent::FolderScanned { path, count, size } => {
            let hwnd = {
                let mut st = shared.borrow_mut();
                match st.info.get_mut(&path) {
                    Some(r) if r.is_dir => r.scanned = Some((count, size)),
                    _ => return,
                }
                st.hwnd
            };
            if let Some(w) = wnd::get(hwnd) {
                render_rows(&w.view.document(), shared);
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
        Some(i) if i > 0 => p[..i].to_string(),
        _ => String::new(),
    }
}

fn file_name_of(p: &str) -> String {
    match p.rfind(['\\', '/']) {
        Some(i) => p[i + 1..].to_string(),
        None => p.to_string(),
    }
}

fn ext_of(p: &str) -> String {
    let name = file_name_of(p);
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// 경로 비교용 정규화(구분자 통일 + 끝 슬래시 제거 + 소문자, Windows 는 대소문자 무시)
fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// 첫 입력의 폴더/이름 기준 출력 경로 제안(OS 형식)
fn suggest_output(inputs: &[String], format: &str) -> String {
    let Some(first) = inputs.first() else { return String::new() };
    let dir = parent_dir(first);
    let name = format!("{}.{format}", fsdir::compress_stem(first));
    to_os_path(&if dir.is_empty() { name } else { format!("{dir}/{name}") })
}

/// 출력 경로의 확장자를 포맷에 맞춘다, 아는 확장자면 치환 아니면 덧붙임
fn retarget_output(output: &str, format: &str) -> String {
    let ext = ext_of(output);
    if FORMATS.contains(&ext.as_str()) {
        format!("{}.{format}", &output[..output.len() - ext.len() - 1])
    } else {
        format!("{output}.{format}")
    }
}

// ── 화면 ──────────────────────────────────────────────────

fn render(win: &Window, shared: &Shared) {
    let (src, theme) = {
        let st = shared.borrow();
        (ui::html(&ui::COMPRESS, &st.lang), ui::theme(&settings::load().theme))
    };
    let _ = win.view.load_html(&src);
    ui::apply_dir(&win.view, &shared.borrow().lang);
    ui::apply_theme(&win.view, &ui::COMPRESS, theme);
    let doc = win.view.document();
    render_rows(&doc, shared);
    sync_form(&doc, &shared.borrow());
    wire(doc, shared);
}

/// 입력 목록 전체를 다시 그린다, 아이콘은 확장자별 시스템 것(한 번만 등록)
fn render_rows(doc: &Document<'_>, shared: &Shared) {
    let Some(box_) = doc.get_element_by_id("rows") else { return };
    for c in box_.children().collect::<Vec<_>>() {
        c.remove();
    }
    let mut st = shared.borrow_mut();
    let lang = st.lang.clone();
    let rows: Vec<(String, RowInfo)> = st
        .inputs
        .iter()
        .map(|p| (p.clone(), st.info.get(p).cloned().unwrap_or(RowInfo { size: 0, is_dir: false, scanned: None })))
        .collect();
    for (i, (path, info)) in rows.iter().enumerate() {
        let Ok(item) = doc.create_element("div") else { continue };
        let sel = st.selected.contains(path);
        let _ = item.set_attribute("class", if sel { "item sel" } else { "item" });
        let _ = item.set_attribute("data-index", &i.to_string());
        let _ = item.set_attribute("title", path);
        // 이름 칸
        if let Ok(name) = doc.create_element("span") {
            let _ = name.set_attribute("class", "c-name");
            let src = if info.is_dir {
                "sys-folder.png".to_string()
            } else {
                let ext = ext_of(path);
                let key = format!("ico:{ext}");
                if !st.icons.contains(&key) {
                    if let Some(png) = crate::sysicon::icon_png(&ext, false) {
                        let _ = doc.set_image(&key, &png);
                    }
                    st.icons.insert(key.clone());
                }
                key
            };
            if let Ok(img) = doc.create_element("img") {
                let _ = img.set_attribute("class", "ic");
                let _ = img.set_attribute("src", &src);
                let _ = name.append_child(img);
            }
            let mut label = file_name_of(path);
            if let Some((count, _)) = info.scanned {
                label.push(' ');
                label.push_str(&tf("compress.folderCount", &lang, &[("count", &count.to_string())]));
            }
            if let (Ok(span), Ok(text)) = (doc.create_element("span"), doc.create_text(&label)) {
                let _ = span.set_attribute("class", "txt");
                let _ = span.append_child(text);
                let _ = name.append_child(span);
            }
            let _ = item.append_child(name);
        }
        // 크기 칸, 폴더는 집계 전이면 …
        let size_text = match (info.is_dir, info.scanned) {
            (true, Some((_, total))) => format_size(total),
            (true, None) => "…".to_string(),
            (false, _) => format_size(info.size),
        };
        if let (Ok(span), Ok(text)) = (doc.create_element("span"), doc.create_text(&size_text)) {
            let _ = span.set_attribute("class", "c-size");
            let _ = span.append_child(text);
            let _ = item.append_child(span);
        }
        if let (Ok(span), Ok(text)) = (doc.create_element("span"), doc.create_text(path)) {
            let _ = span.set_attribute("class", "c-path");
            let _ = span.append_child(text);
            let _ = item.append_child(span);
        }
        let _ = box_.append_child(item);
    }
    if let Some(e) = doc.get_element_by_id("empty") {
        dom::show_el(e, rows.is_empty());
    }
    if let Some(tl) = doc.get_element_by_id("list-title") {
        let _ = tl.set_text_content(&tf("compress.listTitle", &lang, &[("count", &rows.len().to_string())]));
    }
    if let Some(b) = doc.get_element_by_id("btn-remove") {
        b.set_disabled(st.selected.is_empty());
    }
}

/// 선택 표시만 갱신
fn mark_rows(doc: &Document<'_>, st: &State) {
    for n in doc.query_selector_all("#rows .item") {
        let idx: usize = n.attribute("data-index").and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
        let on = st.inputs.get(idx).map(|p| st.selected.contains(p)).unwrap_or(false);
        n.class_list().set("sel", on);
    }
    if let Some(b) = doc.get_element_by_id("btn-remove") {
        b.set_disabled(st.selected.is_empty());
    }
}

/// 입력칸 값은 다를 때만 넣는다(치는 중에 커서가 튀지 않게)
fn set_input_value(doc: &Document<'_>, id: &str, value: &str) {
    if let Some(i) = doc.get_element_by_id(id) {
        if i.value() != value {
            let _ = i.set_value(value);
        }
    }
}

/// 폼 위젯 ← 상태
fn sync_form(doc: &Document<'_>, st: &State) {
    let el = |id: &str| doc.get_element_by_id(id);
    set_input_value(doc, "output", &st.output);
    if let Some(i) = el("output") {
        i.set_disabled(st.each_mode);
    }
    if let Some(b) = el("btn-pick-output") {
        b.set_disabled(st.each_mode);
    }
    if let Some(n) = el("each-note") {
        dom::show_el(n, st.each_mode);
    }
    set_input_value(doc, "format", &st.format);
    let pw_ok = st.supports_password();
    if let Some(b) = el("btn-pw") {
        b.set_disabled(!pw_ok);
        b.class_list().set("has-pw", st.password_set());
        let _ = b.set_text_content(t(if st.password_set() { "compress.passwordSet" } else { "compress.password" }, &st.lang));
        let _ = b.set_attribute("title", t(if pw_ok { "compress.passwordTitle" } else { "compress.passwordTitleTar" }, &st.lang));
    }
    let panel = st.show_pw && pw_ok;
    if let Some(i) = el("password") {
        dom::show_el(i, panel);
    }
    set_input_value(doc, "password", &st.password);
    if let Some(l) = el("enc-label") {
        dom::show_el(l, panel && st.supports_encrypt_names());
    }
    if let Some(c) = el("encrypt-names") {
        c.set_checked(st.encrypt_names);
        c.set_disabled(st.password.is_empty());
    }
    if let Some(l) = el("aes-label") {
        dom::show_el(l, panel && st.supports_zip_aes());
    }
    if let Some(c) = el("zip-aes") {
        c.set_checked(st.zip_aes);
        c.set_disabled(st.password.is_empty());
    }
    if let Some(n) = el("aes-note") {
        dom::show_el(n, panel && st.supports_zip_aes() && st.zip_aes);
    }
    if let Some(w) = el("pw-warn") {
        dom::show_el(w, panel && st.zip_non_ascii_pw());
    }
    let choice = if st.volume_choice == SPLIT_CUSTOM { "custom".to_string() } else { st.volume_choice.max(0).to_string() };
    set_input_value(doc, "volume", &choice);
    if let Some(i) = el("volume-text") {
        dom::show_el(i, st.volume_choice == SPLIT_CUSTOM);
        i.class_list().set("invalid", !st.volume_text.is_empty() && st.volume_bytes().is_none());
    }
    set_input_value(doc, "volume-text", &st.volume_text);
    if let Some(c) = el("verify-after") {
        c.set_checked(st.verify_after);
    }
    if let Some(c) = el("delete-after") {
        c.set_checked(st.delete_after);
    }
    set_input_value(doc, "level", &st.level.to_string());
    if let Some(c) = el("each-mode") {
        c.set_checked(st.each_mode);
    }
    if let Some(c) = el("after-close") {
        c.set_checked(st.auto_close);
    }
    if let Some(c) = el("after-open") {
        c.set_checked(st.open_after);
    }
    for id in ["low-form", "low-job"] {
        dom::set_checked(*doc, id, st.low_priority);
    }
    let can_start = st.can_run() && !st.busy();
    if let Some(b) = el("btn-start") {
        b.set_disabled(!can_start);
    }
    if let Some(h) = el("hint") {
        let hint = st.start_hint();
        let _ = h.set_text_content(hint);
        dom::show_el(h, !can_start && !hint.is_empty());
    }
}

/// 폼/진행 화면 전환 + 버튼, 진행으로 처음 갈 때만 창을 줄인다
fn sync_screen(win: &Window, shared: &Shared) {
    let doc = win.view.document();
    let (screen, running, first_job) = {
        let mut st = shared.borrow_mut();
        let first = st.screen == Screen::Job && !st.centered_once;
        if first {
            st.centered_once = true;
        }
        (st.screen, st.job.phase == Phase::Running, first)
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
    if screen == Screen::Job {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        st.job.title = t("compress.running", &lang).to_string();
        st.job.badge = if st.batch_mode {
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
        if let Some(e) = w.view.document().get_element_by_id("form-error") {
            let _ = e.set_text_content(msg);
            dom::show_el(e, !msg.is_empty());
        }
    }
}

// ── 입력 목록 ─────────────────────────────────────────────

/// 경로 추가(순서 유지 + 포함관계 중복 제거), 기존 항목이나 그 안이면 건너뛰고 새 폴더 안의 기존 개별 항목은 뺀다
fn add_inputs(shared: &Shared, paths: Vec<String>) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        let mut next = st.inputs.clone();
        for raw in paths {
            if raw.is_empty() {
                continue;
            }
            let np = norm(&raw);
            let covered = next.iter().any(|e| {
                let ne = norm(e);
                ne == np || np.starts_with(&format!("{ne}/"))
            });
            if covered {
                continue;
            }
            next.retain(|e| !norm(e).starts_with(&format!("{np}/")));
            next.push(raw);
        }
        if next == st.inputs {
            return;
        }
        st.inputs = next;
        let hwnd = st.hwnd;
        // 새 항목만 조회, 빠진 것은 정리
        let keep: HashSet<String> = st.inputs.iter().cloned().collect();
        st.info.retain(|k, _| keep.contains(k));
        st.selected.retain(|k| keep.contains(k));
        let unknown: Vec<String> = st.inputs.iter().filter(|p| !st.info.contains_key(*p)).cloned().collect();
        for p in unknown {
            let (size, is_dir) = fsdir::stat_path(&p);
            st.info.insert(p.clone(), RowInfo { size, is_dir, scanned: None });
            if is_dir {
                fsdir::scan_folder(hwnd.0 as isize, p);
            }
        }
        if !st.output_suggested && !st.inputs.is_empty() {
            st.output = suggest_output(&st.inputs, &st.format);
            st.output_suggested = true;
        }
        hwnd
    };
    if let Some(w) = wnd::get(hwnd) {
        render_rows(&w.view.document(), shared);
        sync_form(&w.view.document(), &shared.borrow());
    }
}

fn remove_selected(shared: &Shared) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        if st.selected.is_empty() {
            return;
        }
        let sel = std::mem::take(&mut st.selected);
        st.inputs.retain(|p| !sel.contains(p));
        st.info.retain(|k, _| !sel.contains(k));
        st.anchor = None;
        st.hwnd
    };
    if let Some(w) = wnd::get(hwnd) {
        render_rows(&w.view.document(), shared);
        sync_form(&w.view.document(), &shared.borrow());
    }
    // 폼이 비면 미뤄 둔 독립 요청을 가져간다
    poke(shared);
}

/// 행 선택, Ctrl 누적, Shift 범위, 그 외 단일
fn select_row(shared: &Shared, idx: usize, m: u32) {
    let mut st = shared.borrow_mut();
    let Some(path) = st.inputs.get(idx).cloned() else { return };
    if m & mods::SHIFT != 0 {
        let a = st.anchor.filter(|a| *a < st.inputs.len()).unwrap_or(idx);
        let (lo, hi) = (a.min(idx), a.max(idx));
        st.selected = st.inputs[lo..=hi].iter().cloned().collect();
    } else if m & mods::CTRL != 0 {
        if !st.selected.remove(&path) {
            st.selected.insert(path);
        }
        st.anchor = Some(idx);
    } else {
        let was_only = st.selected.len() == 1 && st.selected.contains(&path);
        st.selected.clear();
        if !was_only {
            st.selected.insert(path);
        }
        st.anchor = Some(idx);
    }
}

// ── 시작, 진행, 마감 ──────────────────────────────────────

/// [압축 시작], internal = 계획의 자동 시작(busy 미참조, 그 busy 가 이 요청 자신)
fn start(shared: &Shared, internal: bool) -> bool {
    {
        let st = shared.borrow();
        let ok = if internal { st.can_run() } else { st.can_run() && !st.busy() };
        if !ok {
            return false;
        }
    }
    set_form_error(shared, "");
    let (each, inputs, format) = {
        let mut st = shared.borrow_mut();
        st.starting = true;
        (st.each_mode, st.inputs.clone(), st.format.clone())
    };
    if each {
        let items = fsdir::plan_each_compress(&inputs, &format);
        if items.is_empty() {
            let msg = {
                let mut st = shared.borrow_mut();
                st.starting = false;
                t("compress.startFailed", &st.lang).to_string()
            };
            set_form_error(shared, &msg);
            refresh(shared);
            return false;
        }
        {
            let mut st = shared.borrow_mut();
            st.batch = items;
            st.batch_index = 0;
            st.batch_issue = false;
            st.batch_mode = true;
            st.job.reset();
        }
        return run_compress_item(shared);
    }
    // 실행 인자는 이 순간 고정
    let (hwnd, output, level, password, encrypt, aes, volume) = {
        let st = shared.borrow();
        (
            st.hwnd,
            st.output.clone(),
            st.level,
            st.effective_password(),
            st.supports_encrypt_names() && st.encrypt_names,
            st.supports_zip_aes() && st.zip_aes,
            st.volume_bytes().unwrap_or(0),
        )
    };
    match ops::create(hwnd.0 as isize, output.clone(), inputs.clone(), &format, level, Some(password.clone()), encrypt, aes, volume) {
        Ok(id) => {
            {
                let mut st = shared.borrow_mut();
                st.job_id = Some(id);
                st.done_target = output;
                st.done_inputs = inputs;
                st.done_password = password;
                st.starting = false;
                st.batch_mode = false;
                st.job.reset();
                st.job.start(Instant::now());
                st.screen = Screen::Job;
            }
            wnd::set_timer(hwnd, TIMER_TICK, 1000);
            refresh(shared);
            true
        }
        Err(e) => {
            let msg = {
                let mut st = shared.borrow_mut();
                st.starting = false;
                err_text(&e.code, &e.message, &st.lang)
            };
            set_form_error(shared, &msg);
            refresh(shared);
            false
        }
    }
}

/// 배치의 현재 원본을 자기 이름의 아카이브로, 로그는 이어 쓰고 진행 표시만 새로
fn run_compress_item(shared: &Shared) -> bool {
    let (hwnd, item, format, level, password, encrypt, aes, volume, line) = {
        let mut st = shared.borrow_mut();
        let Some(item) = st.batch.get(st.batch_index).cloned() else {
            st.starting = false;
            return false;
        };
        st.job_id = None;
        st.starting = true;
        let line = format!(
            "{} {}",
            tf("progress.batchItem", &st.lang, &[("index", &(st.batch_index + 1).to_string()), ("count", &st.batch.len().to_string())]),
            file_name_of(&item.output)
        );
        (
            st.hwnd,
            item,
            st.format.clone(),
            st.level,
            st.effective_password(),
            st.supports_encrypt_names() && st.encrypt_names,
            st.supports_zip_aes() && st.zip_aes,
            st.volume_bytes().unwrap_or(0),
            line,
        )
    };
    match ops::create(hwnd.0 as isize, item.output.clone(), vec![item.input.clone()], &format, level, Some(password.clone()), encrypt, aes, volume) {
        Ok(id) => {
            {
                let mut st = shared.borrow_mut();
                st.job_id = Some(id);
                st.done_target = item.output.clone();
                st.done_inputs = vec![item.input.clone()];
                st.done_password = password;
                st.job.note([line]);
                st.job.percent = 0;
                st.job.done = 0;
                st.job.total = 0;
                st.job.current = file_name_of(&item.input);
                st.job.start(Instant::now());
                st.screen = Screen::Job;
                st.starting = false;
            }
            wnd::set_timer(hwnd, TIMER_TICK, 1000);
            refresh(shared);
            true
        }
        Err(e) => {
            // 시작 실패 → 다음 항목으로(전체 결과는 ok 가 아니다)
            let last = {
                let mut st = shared.borrow_mut();
                st.batch_issue = true;
                let msg = err_text(&e.code, &e.message, &st.lang);
                st.job.note([format!("{line} — {msg}")]);
                st.batch_index + 1 >= st.batch.len()
            };
            if !last {
                shared.borrow_mut().batch_index += 1;
                return run_compress_item(shared);
            }
            let done = t("compress.doneOk", &shared.borrow().lang).to_string();
            finish_with(shared, "warning", done);
            false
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
            format!("{}: {}", t("log.compressDone", &st.lang), st.done_target)
        } else {
            String::new()
        };
        st.job_id = None;
        st.starting = false;
        st.post_then = None;
        wnd::kill_timer(st.hwnd, TIMER_TICK);
    }
    refresh(shared);
}

/// 완료 후 동작, 성공일 때만, 미뤄 둔 요청이 자동 닫기보다 먼저다
fn after_done(shared: &Shared, ok: bool) {
    if !ok {
        return;
    }
    let (open_after, auto_close, folder, hwnd, pending) = {
        let st = shared.borrow();
        (st.open_after, st.auto_close, st.done_folder(), st.hwnd, !st.pending.is_empty())
    };
    if open_after && !folder.is_empty() {
        let _ = fsdir::open_folder(&folder);
    }
    if auto_close && !pending {
        if let Some(w) = wnd::get(hwnd) {
            w.close();
        }
    }
}

/// 작업 완료, 빠진 항목은 쌓고(배치에서 앞 항목이 묻히지 않게) ok 면 압축 후 처리로
fn on_job_finished(shared: &Shared, status: &str, missing: &[zipmania_archive::MissingItem], missing_total: usize) {
    shared.borrow_mut().finishing = true;
    let (lang, batch) = {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        let lines = missing_log_lines(&lang, missing, missing_total, t("log.compressFailed", &lang));
        st.job.failed += missing_total.max(missing.len());
        let first = lines.first().cloned();
        st.job.note(lines);
        st.job.current = first.unwrap_or_default();
        (lang, st.batch_mode)
    };
    shared.borrow_mut().finishing = false;
    if batch && status != "canceled" {
        if status == "ok" {
            start_post(shared, PostThen::Batch);
        } else {
            post_finish(shared, PostThen::Batch, status, String::new());
        }
        return;
    }
    if status == "ok" {
        start_post(shared, PostThen::Single);
        return;
    }
    let msg = match status {
        "canceled" => t("compress.doneCanceled", &lang).to_string(),
        _ => {
            let first = shared.borrow().job.current.clone();
            if first.is_empty() { t("compress.doneOk", &lang).to_string() } else { first }
        }
    };
    if status != "canceled" {
        shared.borrow_mut().job.percent = 100;
    }
    finish_with(shared, status, msg);
    poke(shared);
}

/// 압축 후 검사(워커, Verified 이벤트) → 원본 삭제 → 마감, 대상 = done_target, 원본 = done_inputs
fn start_post(shared: &Shared, then: PostThen) {
    let (hwnd, verify, target, password, lang) = {
        let mut st = shared.borrow_mut();
        st.post_then = Some(then);
        (st.hwnd, st.verify_after, st.done_target.clone(), st.done_password.clone(), st.lang.clone())
    };
    if verify {
        {
            let mut st = shared.borrow_mut();
            st.job.note([t("log.verifying", &lang).to_string()]);
            st.job.current = t("log.verifying", &lang).to_string();
        }
        render_job(hwnd, shared);
        ops::verify_archive(hwnd.0 as isize, target, if password.is_empty() { None } else { Some(password) });
        return;
    }
    post_delete(shared, then);
}

fn on_verified(shared: &Shared, error: Option<(String, String)>) {
    let Some(then) = shared.borrow().post_then else { return };
    let lang = shared.borrow().lang.clone();
    match error {
        None => {
            shared.borrow_mut().job.note([t("log.verifyOk", &lang).to_string()]);
            post_delete(shared, then);
        }
        Some((code, message)) => {
            let line = format!("{} {}", t("log.verifyFailed", &lang), err_text(&code, &message, &lang));
            shared.borrow_mut().job.note([line.clone()]);
            post_finish(shared, then, "warning", line);
        }
    }
}

/// 검사(있다면)를 통과했을 때만 원본 삭제, 이 작업에 넣은 입력만
fn post_delete(shared: &Shared, then: PostThen) {
    let (delete, inputs, lang) = {
        let st = shared.borrow();
        (st.delete_after, st.done_inputs.clone(), st.lang.clone())
    };
    if delete {
        let failed: Vec<String> =
            paths::remove_paths(&inputs).into_iter().filter_map(|(p, r)| r.err().map(|e| format!("{p}: {e}"))).collect();
        if !failed.is_empty() {
            let label = t("log.deleteFailed", &lang);
            let lines: Vec<String> = failed.iter().map(|f| format!("{label} {f}")).collect();
            shared.borrow_mut().job.note(lines);
            let msg = format!("{label} {}", failed[0]);
            post_finish(shared, then, "warning", msg);
            return;
        }
        shared.borrow_mut().job.note([tf("log.sourcesDeleted", &lang, &[("count", &inputs.len().to_string())])]);
    }
    post_finish(shared, then, "ok", String::new());
}

/// 압축 후 처리 결과로 이 항목/작업을 마감, 배치는 다음 항목으로
fn post_finish(shared: &Shared, then: PostThen, status: &str, message: String) {
    let lang = shared.borrow().lang.clone();
    match then {
        PostThen::Batch => {
            let last = {
                let mut st = shared.borrow_mut();
                st.post_then = None;
                st.batch_issue |= status != "ok";
                st.batch_index + 1 >= st.batch.len()
            };
            if !last {
                shared.borrow_mut().batch_index += 1;
                run_compress_item(shared);
                return;
            }
            let issue = shared.borrow().batch_issue;
            shared.borrow_mut().job.percent = 100;
            finish_with(shared, if issue { "warning" } else { "ok" }, t("compress.doneOk", &lang).to_string());
            after_done(shared, !issue);
        }
        PostThen::Single => {
            let msg = if status == "ok" { t("compress.doneOk", &lang).to_string() } else { message };
            shared.borrow_mut().job.percent = 100;
            finish_with(shared, status, msg);
            after_done(shared, status == "ok");
        }
    }
    poke(shared);
}

/// 작업 실패, 배치는 이 원본을 건너뛰고 다음으로(전체 결과는 ok 가 아니다)
fn on_job_errored(shared: &Shared, code: &str, message: &str) {
    let (batch, lang) = {
        let st = shared.borrow();
        (st.batch_mode, st.lang.clone())
    };
    let text = err_text(code, message, &lang);
    if batch {
        shared.borrow_mut().job.note([text]);
        post_finish(shared, PostThen::Batch, "error", String::new());
        return;
    }
    finish_with(shared, "error", text);
    poke(shared);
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
    s.compress_auto_close = auto_close;
    s.compress_open_folder = open_after;
    if settings::save(&s).is_ok() {
        wnd::broadcast_settings(&s);
    }
}

/// 낮은 우선순위를 설정에 저장, 도는 작업에는 broadcast_settings 가 바로 적용
fn persist_low_priority(on: bool) {
    let (mut s, trusted) = settings::load_checked();
    if !trusted {
        return;
    }
    s.low_priority = on;
    if settings::save(&s).is_ok() {
        wnd::broadcast_settings(&s);
    }
}

// ── 리스너 ────────────────────────────────────────────────

fn row_index_of(target: Element<'_>) -> Option<usize> {
    let mut e = Some(target);
    while let Some(el) = e {
        if let Some(i) = el.attribute("data-index") {
            return i.parse().ok();
        }
        if el.attribute("id").as_deref() == Some("rows") {
            return None;
        }
        e = el.parent();
    }
    None
}

fn wire(doc: Document<'_>, shared: &Shared) {
    let el = |id: &str| doc.get_element_by_id(id);

    // 목록: 누르는 즉시 선택(좌클릭), Ctrl 누적, Shift 범위
    if let Some(rows) = el("rows") {
        let sh = shared.clone();
        rows.on("mousedown", move |ev| {
            if ev.button() != 0 {
                return;
            }
            let Some(i) = row_index_of(ev.target()) else { return };
            select_row(&sh, i, ev.mods());
            mark_rows(&doc, &sh.borrow());
        });
    }
    if let Some(b) = el("btn-add-files") {
        let sh = shared.clone();
        b.on("click", move |_| {
            let (hwnd, lang) = {
                let st = sh.borrow();
                (st.hwnd, st.lang.clone())
            };
            let picked = filedlg::pick_paths(hwnd, t("dialog.pickFiles", &lang), false);
            add_inputs(&sh, picked);
        });
    }
    if let Some(b) = el("btn-add-folders") {
        let sh = shared.clone();
        b.on("click", move |_| {
            let (hwnd, lang) = {
                let st = sh.borrow();
                (st.hwnd, st.lang.clone())
            };
            let picked = filedlg::pick_paths(hwnd, t("dialog.pickFolders", &lang), true);
            add_inputs(&sh, picked);
        });
    }
    if let Some(b) = el("btn-remove") {
        let sh = shared.clone();
        b.on("click", move |_| remove_selected(&sh));
    }
    // 출력 경로
    if let Some(i) = el("output") {
        let sh = shared.clone();
        i.on("input", move |ev| {
            {
                let mut st = sh.borrow_mut();
                st.output = ev.target().value().trim().to_string();
                st.output_suggested = true;
            }
            sync_form(&doc, &sh.borrow());
        });
    }
    if let Some(b) = el("btn-pick-output") {
        let sh = shared.clone();
        b.on("click", move |_| {
            let (hwnd, lang, current) = {
                let st = sh.borrow();
                (st.hwnd, st.lang.clone(), st.output.clone())
            };
            let filters: Vec<(String, String)> = FORMATS
                .iter()
                .map(|e| (tf("dialog.archiveOf", &lang, &[("ext", &e.to_uppercase())]), e.to_string()))
                .collect();
            let Some(picked) = filedlg::pick_save(hwnd, t("dialog.saveArchive", &lang), &current, &filters) else { return };
            {
                let mut st = sh.borrow_mut();
                st.output = picked.clone();
                st.output_suggested = true;
                // 고른 확장자에 맞춰 포맷 동기화
                let ext = ext_of(&picked);
                if FORMATS.contains(&ext.as_str()) && ext != st.format {
                    st.format = ext;
                    apply_format_side_effects(&mut st);
                }
            }
            sync_form(&doc, &sh.borrow());
        });
    }
    // 포맷, 바꾸면 출력 확장자도 맞춘다
    if let Some(s) = el("format") {
        let sh = shared.clone();
        s.on("change", move |ev| {
            {
                let mut st = sh.borrow_mut();
                st.format = ev.target().value();
                if !st.output.is_empty() {
                    st.output = retarget_output(&st.output.clone(), &st.format.clone());
                }
                apply_format_side_effects(&mut st);
            }
            sync_form(&doc, &sh.borrow());
        });
    }
    if let Some(b) = el("btn-pw") {
        let sh = shared.clone();
        b.on("click", move |_| {
            {
                let mut st = sh.borrow_mut();
                st.show_pw = !st.show_pw;
            }
            sync_form(&doc, &sh.borrow());
            if sh.borrow().show_pw {
                if let Some(i) = doc.get_element_by_id("password") {
                    i.focus();
                }
            }
        });
    }
    if let Some(i) = el("password") {
        let sh = shared.clone();
        i.on("input", move |ev| {
            sh.borrow_mut().password = ev.target().value();
            sync_form(&doc, &sh.borrow());
        });
    }
    if let Some(c) = el("encrypt-names") {
        let sh = shared.clone();
        c.on("change", move |ev| sh.borrow_mut().encrypt_names = ev.target().is_checked());
    }
    if let Some(c) = el("zip-aes") {
        let sh = shared.clone();
        c.on("change", move |ev| {
            sh.borrow_mut().zip_aes = ev.target().is_checked();
            sync_form(&doc, &sh.borrow());
        });
    }
    // 분할
    if let Some(s) = el("volume") {
        let sh = shared.clone();
        s.on("change", move |ev| {
            {
                let mut st = sh.borrow_mut();
                let v = ev.target().value();
                st.volume_choice = if v == "custom" { SPLIT_CUSTOM } else { v.parse().unwrap_or(0) };
            }
            sync_form(&doc, &sh.borrow());
            if sh.borrow().volume_choice == SPLIT_CUSTOM {
                if let Some(i) = doc.get_element_by_id("volume-text") {
                    i.focus();
                }
            }
        });
    }
    if let Some(i) = el("volume-text") {
        let sh = shared.clone();
        i.on("input", move |ev| {
            sh.borrow_mut().volume_text = ev.target().value();
            sync_form(&doc, &sh.borrow());
        });
    }
    if let Some(c) = el("verify-after") {
        let sh = shared.clone();
        c.on("change", move |ev| sh.borrow_mut().verify_after = ev.target().is_checked());
    }
    if let Some(c) = el("delete-after") {
        let sh = shared.clone();
        c.on("change", move |ev| sh.borrow_mut().delete_after = ev.target().is_checked());
    }
    if let Some(s) = el("level") {
        let sh = shared.clone();
        s.on("change", move |ev| sh.borrow_mut().level = ev.target().value().parse().unwrap_or(5));
    }
    if let Some(c) = el("each-mode") {
        let sh = shared.clone();
        c.on("change", move |ev| {
            sh.borrow_mut().each_mode = ev.target().is_checked();
            sync_form(&doc, &sh.borrow());
        });
    }
    for id in ["low-form", "low-job"] {
        if let Some(c) = el(id) {
            c.on("change", move |ev| persist_low_priority(ev.target().is_checked()));
        }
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
    if let Some(b) = el("btn-start") {
        let sh = shared.clone();
        b.on("click", move |_| {
            start(&sh, false);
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
            let d = sh.borrow().done_folder();
            if !d.is_empty() {
                let _ = fsdir::open_folder(&d);
            }
        });
    }
    if let Some(b) = el("btn-job-close") {
        let sh = shared.clone();
        b.on("click", move |_| close_window(&sh));
    }
}

/// tar 는 암호 무의미, 7z 아니면 파일명 암호화 없음, zip 아니면 AES 선택 없음
fn apply_format_side_effects(st: &mut State) {
    if st.format == "tar" {
        st.password.clear();
        st.show_pw = false;
    }
    if st.format != "7z" {
        st.encrypt_names = false;
    }
    if st.format != "zip" {
        st.zip_aes = false;
    }
}

fn close_window(shared: &Shared) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        w.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 탐색기 즉시 zip 한 건
    fn auto(name: &str) -> CompressLaunch {
        CompressLaunch {
            inputs: vec![format!("C:/{name}.txt")],
            format: Some("zip".into()),
            output: Some(format!("C:/{name}.zip")),
            auto_start: true,
            ..Default::default()
        }
    }

    fn plain(paths: &[&str]) -> CompressLaunch {
        CompressLaunch { inputs: paths.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn apply(a: Action) -> Plan {
        match a {
            Action::Apply(p) => p,
            other => panic!("apply 가 아니다: {other:?}"),
        }
    }

    /// 즉시 ZIP A → B 는 각각 자기 아카이브로, 완료 화면의 입력을 물려주면 A+B → B.zip
    #[test]
    fn 즉시_zip_은_각각_자기_아카이브로_간다() {
        let a = apply(plan_launch(false, false, &auto("A")));
        assert_eq!(a.mode, Mode::Auto);
        assert_eq!(a.output.as_deref(), Some("C:/A.zip"));
        assert!(a.reset);
        let b = apply(plan_launch(false, true, &auto("B")));
        assert!(b.reset);
        assert_eq!(b.paths, vec!["C:/B.txt".to_string()]);
    }

    /// 폼에 미처리 입력이 있으면 독립 요청(자동, 배치)은 큐에 남는다, 일반 요청은 얹는다
    #[test]
    fn 미처리_폼은_독립_요청을_밀어내지_않는다() {
        assert_eq!(plan_launch(true, false, &auto("B")), Action::Hold);
        let batch = CompressLaunch {
            batch: vec![CompressBatchItem { input: "C:/a".into(), output: "C:/a.zip".into() }],
            ..Default::default()
        };
        assert_eq!(plan_launch(true, false, &batch), Action::Hold);
        let p = apply(plan_launch(true, false, &plain(&["C:/x.txt"])));
        assert_eq!(p.mode, Mode::Form);
        assert!(!p.reset);
        assert!(p.options.is_none());
    }

    /// 빈 요청은 무시, 자동 시작이라도 출력이나 입력이 없으면 독립 작업이 아니다
    #[test]
    fn 빈_요청과_반쪽_자동_요청() {
        assert_eq!(plan_launch(false, false, &CompressLaunch::default()), Action::Ignore);
        let mut l = auto("A");
        l.output = Some(String::new());
        assert!(!is_standalone(&l));
        let mut l = auto("A");
        l.inputs.clear();
        assert!(!is_standalone(&l));
    }

    /// 명령줄 옵션은 자동 시작 요청에만 실린다
    #[test]
    fn 옵션은_독립_요청에만() {
        let mut l = auto("A");
        l.level = Some(9);
        l.verify = true;
        let p = apply(plan_launch(false, false, &l));
        assert_eq!(p.options, Some(Options { level: Some(9), password: None, volume: None, verify: true, delete_sources: false }));
        let mut l = plain(&["C:/x"]);
        l.level = Some(9);
        assert!(apply(plan_launch(false, false, &l)).options.is_none());
    }

    #[test]
    fn 출력_제안과_확장자_치환() {
        assert_eq!(suggest_output(&["D:/Work/Docs".into()], "zip"), "D:\\Work\\Docs.zip");
        assert_eq!(suggest_output(&["D:\\Work\\a.tar.gz".into()], "7z"), "D:\\Work\\a.tar.7z");
        // 실제 폴더는 이름의 점을 확장자로 보지 않는다
        let d = std::env::temp_dir().join(format!("zipmania_suggest_{}.22", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let got = suggest_output(&[d.to_string_lossy().to_string()], "zip");
        let _ = std::fs::remove_dir(&d);
        assert_eq!(file_name_of(&got), format!("zipmania_suggest_{}.22.zip", std::process::id()));
        assert_eq!(retarget_output("D:\\x\\a.ZIP", "7z"), "D:\\x\\a.7z");
        assert_eq!(retarget_output("D:\\x\\a.bin", "zip"), "D:\\x\\a.bin.zip");
    }
}
