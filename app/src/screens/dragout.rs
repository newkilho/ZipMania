//! 탐색기로 끌어 놓기 진행 창, 놓는 순간 캐시 폴더로 해제 + 진행/결과(jobview), 끝날 때까지 중첩 메시지 루프 (D3.15)
//! 전부 풀림 = 창 닫고 드롭, 취소 = 닫고 드롭 취소, 경고/오류 = 결과를 보여 주고 사용자가 닫으면 드롭 취소
//! 암호 필요/틀림 = 같은 창에서 암호 입력 → 다시 해제, 입력 취소 = 드롭 취소

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use kilhoui::{key, Document};
use klib_dom as dom;
use crate::jobs::{self, JobEvent, WM_JOB};
use crate::screens::jobview::{JobView, Phase};
use crate::settings;
use crate::text::{err_text, missing_log_lines, t};
use crate::update::language_from;
use crate::wnd::{Window, HWND, LPARAM, WPARAM};
use crate::{ops, ui, wnd};

const CLASS: &str = "ZipManiaDragOut";
const SIZE: (i32, i32) = (480, 360);
const TIMER_TICK: usize = 1;

struct State {
    hwnd: HWND,
    lang: String,
    job: JobView,
    job_id: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    ok: bool,
    closed: bool,
    archive: String,
    dest: PathBuf,
    selected: Vec<String>,
}

type Shared = Rc<RefCell<State>>;

/// selected(내부 경로, 폴더 포함)를 dest 아래 경로 유지로 해제, 전부 풀렸으면 true, owner = 모달로 잠글 창
pub fn run(owner: HWND, archive: &str, dest: &Path, selected: Vec<String>) -> bool {
    let lang = language_from(&settings::load().language);
    let shared: Shared = Rc::new(RefCell::new(State {
        hwnd: HWND::default(),
        lang: lang.clone(),
        job: JobView::default(),
        job_id: None,
        cancel: None,
        ok: false,
        closed: false,
        archive: archive.to_string(),
        dest: dest.to_path_buf(),
        selected,
    }));
    let title = t("extract.windowTitle", &lang).to_string();
    let win = wnd::create(
        &wnd::Spec {
            class: CLASS,
            title: &title,
            width: SIZE.0,
            height: SIZE.1,
            min_width: SIZE.0,
            min_height: SIZE.1,
            resizable: false,
            dialog: true,
            owner: Some(owner),
        },
        Some(Box::new(Handler { state: shared.clone() })),
    );
    let hwnd = win.hwnd;
    shared.borrow_mut().hwnd = hwnd;
    render(&win, &shared);
    start(&shared, None);
    win.show();
    drop(win);

    let sh = shared.clone();
    wnd::pump_until(move || sh.borrow().closed);
    let ok = shared.borrow().ok;
    ok
}

/// 해제 시작(password None = 세션 암호), 진행 표시 초기화
fn start(shared: &Shared, password: Option<String>) {
    let (hwnd, lang, archive, dest, selected) = {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        st.job.reset();
        st.job.title = t("progress.extracting", &lang).to_string();
        st.job.start(Instant::now());
        (st.hwnd, lang, st.archive.clone(), st.dest.to_string_lossy().to_string(), st.selected.clone())
    };
    match ops::extract_for_drag(hwnd.0 as isize, archive, dest, selected, password) {
        Ok((id, cancel)) => {
            let mut st = shared.borrow_mut();
            st.job_id = Some(id);
            st.cancel = Some(cancel);
            wnd::set_timer(hwnd, TIMER_TICK, 1000);
        }
        Err(e) => finish_with(shared, "error", err_text(&e.code, &e.message, &lang)),
    }
    sync_buttons(shared);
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
            if st.job.phase == Phase::Running {
                st.job.tick(Instant::now());
                let lang = st.lang.clone();
                st.job.render(&win.view.document(), &lang);
            }
        }
    }

    /// 진행 중 닫기 = 취소 요청만, 창은 취소 완료 이벤트가 닫는다
    fn close(&self, _win: &Window) -> bool {
        let st = self.state.borrow();
        if st.job_id.is_some() {
            request_cancel(&st);
            return false;
        }
        true
    }

    fn destroyed(&self, win: &Window) {
        jobs::discard(win.hwnd.0 as isize);
        wnd::kill_timer(win.hwnd, TIMER_TICK);
        self.state.borrow_mut().closed = true;
    }

    fn settings_changed(&self, win: &Window, s: &settings::Settings) {
        ui::apply_theme(&win.view, &ui::DRAGOUT, ui::theme(&s.theme));
    }
}

fn render(win: &Window, shared: &Shared) {
    let lang = shared.borrow().lang.clone();
    let _ = win.view.load_html(&ui::html(&ui::DRAGOUT, &lang));
    ui::apply_dir(&win.view, &lang);
    ui::apply_theme(&win.view, &ui::DRAGOUT, ui::theme(&settings::load().theme));
    let doc = win.view.document();
    let hwnd = win.hwnd;
    if let Some(b) = doc.get_element_by_id("btn-job-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| request_cancel(&sh.borrow()));
    }
    if let Some(b) = doc.get_element_by_id("btn-job-close") {
        b.on("click", move |_| {
            if let Some(w) = wnd::get(hwnd) {
                w.close();
            }
        });
    }
    // 암호 창
    if let Some(i) = doc.get_element_by_id("pw-input") {
        let sh = shared.clone();
        i.on("keydown", move |ev| {
            if ev.key_code() == key::ENTER {
                ev.stop_propagation();
                submit_password(&doc, &sh);
            } else if ev.key_code() == key::ESCAPE {
                ev.stop_propagation();
                close_now(&sh);
            }
        });
    }
    if let Some(b) = doc.get_element_by_id("pw-ok") {
        let sh = shared.clone();
        b.on("click", move |_| submit_password(&doc, &sh));
    }
    if let Some(b) = doc.get_element_by_id("pw-cancel") {
        let sh = shared.clone();
        b.on("click", move |_| close_now(&sh));
    }
}

/// 암호 입력 창 표시(진행 표시 위), wrong = 틀린 암호 안내
fn ask_password(shared: &Shared, wrong: bool) {
    let (hwnd, lang, name) = {
        let mut st = shared.borrow_mut();
        st.job_id = None;
        st.cancel = None;
        wnd::kill_timer(st.hwnd, TIMER_TICK);
        let name = Path::new(&st.archive).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        (st.hwnd, st.lang.clone(), name)
    };
    let Some(w) = wnd::get(hwnd) else { return };
    let doc = w.view.document();
    if let Some(f) = doc.get_element_by_id("pw-file") {
        let _ = f.set_text_content(&name);
    }
    if let Some(e) = doc.get_element_by_id("pw-error") {
        let _ = e.set_text_content(t("extract.wrongPassword", &lang));
        dom::show_el(e, wrong);
    }
    dom::show(doc, "ov-password", true);
    if let Some(i) = doc.get_element_by_id("pw-input") {
        let _ = i.set_value("");
        i.focus();
    }
}

/// 입력한 암호로 다시 해제
fn submit_password(doc: &Document<'_>, shared: &Shared) {
    let pw = doc.get_element_by_id("pw-input").map(|i| i.value()).unwrap_or_default();
    if pw.is_empty() {
        return;
    }
    if let Some(i) = doc.get_element_by_id("pw-input") {
        let _ = i.set_value("");
        i.blur();
    }
    dom::show(*doc, "ov-password", false);
    start(shared, Some(pw));
}

fn request_cancel(st: &State) {
    if let Some(c) = &st.cancel {
        c.store(true, Ordering::Relaxed);
    }
}

fn dispatch(shared: &Shared, ev: JobEvent) {
    let mine = |id: &str| shared.borrow().job_id.as_deref() == Some(id);
    match ev {
        JobEvent::Progress(p) => {
            if !mine(&p.job_id) {
                return;
            }
            {
                let mut st = shared.borrow_mut();
                st.job.progress(p.percent, p.done, p.total, Instant::now());
                st.job.current = if p.current_file.is_empty() {
                    String::new()
                } else {
                    format!("{}: {}", t("progress.extracting", &st.lang), p.current_file)
                };
            }
            render_job(shared);
        }
        JobEvent::Done(d) => {
            if !mine(&d.job_id) {
                return;
            }
            let lang = shared.borrow().lang.clone();
            match d.status.as_str() {
                "ok" => {
                    shared.borrow_mut().ok = true;
                    close_now(shared);
                }
                "canceled" => close_now(shared),
                _ => {
                    let lines = missing_log_lines(&lang, &d.missing, d.missing_total, t("log.extractFailed", &lang));
                    {
                        let mut st = shared.borrow_mut();
                        st.job.note(lines);
                        st.job.failed += d.missing_total.max(d.missing.len());
                    }
                    finish_with(shared, "warning", t("extract.doneWarn", &lang).to_string());
                }
            }
        }
        JobEvent::Error(e) => {
            if !mine(&e.job_id) {
                return;
            }
            if e.code == "password_required" || e.code == "wrong_password" {
                ask_password(shared, e.code == "wrong_password");
                return;
            }
            let lang = shared.borrow().lang.clone();
            finish_with(shared, "error", err_text(&e.code, &e.message, &lang));
        }
        _ => {}
    }
}

/// 작업 등록을 내려놓고 창 닫기(close 핸들러가 막지 않게)
fn close_now(shared: &Shared) {
    let hwnd = {
        let mut st = shared.borrow_mut();
        st.job_id = None;
        st.hwnd
    };
    if let Some(w) = wnd::get(hwnd) {
        w.close();
    }
}

/// 진행 화면을 결과로 마감, 창은 사용자가 닫는다
fn finish_with(shared: &Shared, status: &str, message: String) {
    {
        let mut st = shared.borrow_mut();
        st.job.finish(status, message, Instant::now());
        st.job.current = String::new();
        st.job_id = None;
        wnd::kill_timer(st.hwnd, TIMER_TICK);
    }
    sync_buttons(shared);
    render_job(shared);
}

fn sync_buttons(shared: &Shared) {
    let (hwnd, running) = {
        let st = shared.borrow();
        (st.hwnd, st.job.phase == Phase::Running)
    };
    if let Some(w) = wnd::get(hwnd) {
        let doc = w.view.document();
        if let Some(b) = doc.get_element_by_id("btn-job-cancel") {
            dom::show_el(b, running);
        }
        if let Some(b) = doc.get_element_by_id("btn-job-close") {
            dom::show_el(b, !running);
        }
    }
    render_job(shared);
}

fn render_job(shared: &Shared) {
    let hwnd = shared.borrow().hwnd;
    if let Some(w) = wnd::get(hwnd) {
        let mut st = shared.borrow_mut();
        let lang = st.lang.clone();
        st.job.render(&w.view.document(), &lang);
    }
}
