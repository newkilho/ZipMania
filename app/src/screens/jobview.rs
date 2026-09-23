//! 작업 진행/완료 화면(parts/job-view.html)의 상태와 DOM 반영, 압축 창과 해제 창 공용(사본 금지)
//! 위쪽 log = 쌓이는 줄(요약, 배치 항목, 실패), 아래 current = 계속 덮어쓰는 한 줄, 버튼은 창마다

use std::time::Instant;

use kilhoui::Document;

use crate::progress::{format_duration, format_speed, Meter};
use crate::text::{format_size, t, tf};

/// 화면에 남기는 로그 줄 상한, 배치 길이만큼 DOM 이 늘지 않게
pub const LOG_CAP: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Running,
    Done,
}

/// 결과 종류, status 문자열(ok/warning/canceled/error) → 색과 아이콘
fn result_class(status: &str) -> (&'static str, &'static str) {
    match status {
        "ok" => ("ok", "✓"),
        "warning" => ("warn", "⚠"),
        "canceled" => ("cancel", "⨯"),
        _ => ("err", "⚠"),
    }
}

#[derive(Debug, Clone)]
pub struct JobView {
    pub phase: Phase,
    pub title: String,
    pub badge: String,
    pub percent: u8,
    pub done: u64,
    pub total: u64,
    pub meter: Option<Meter>,
    pub elapsed_sec: f64,
    pub log: Vec<String>,
    pub current: String,
    pub failed: usize,
    pub result: Option<(String, String)>,
    rendered_log: usize,
}

impl Default for JobView {
    fn default() -> Self {
        JobView {
            phase: Phase::Running,
            title: String::new(),
            badge: String::new(),
            percent: 0,
            done: 0,
            total: 0,
            meter: None,
            elapsed_sec: 0.0,
            log: Vec::new(),
            current: String::new(),
            failed: 0,
            result: None,
            rendered_log: 0,
        }
    }
}

impl JobView {
    /// 로그 한 줄(또는 여럿) 추가, 상한을 넘으면 앞에서 버린다
    pub fn note<I: IntoIterator<Item = String>>(&mut self, lines: I) {
        self.log.extend(lines);
        if self.log.len() > LOG_CAP {
            let drop = self.log.len() - LOG_CAP;
            self.log.drain(..drop);
            self.rendered_log = 0;
        }
    }

    /// 진행 표시 초기화(다음 작업 준비)
    pub fn reset(&mut self) {
        self.meter = None;
        self.done = 0;
        self.total = 0;
        self.percent = 0;
        self.elapsed_sec = 0.0;
        self.log.clear();
        self.rendered_log = 0;
        self.failed = 0;
        self.current.clear();
        self.result = None;
    }

    pub fn start(&mut self, now: Instant) {
        self.meter = Some(Meter::new(now, 0));
        self.phase = Phase::Running;
        self.result = None;
    }

    /// 진행 바이트 반영, 속도는 표본 간격을 두고 갱신
    pub fn progress(&mut self, percent: u8, done: u64, total: u64, now: Instant) {
        self.percent = percent;
        self.done = done;
        self.total = total;
        match &mut self.meter {
            Some(m) => m.sample(done, now),
            None => self.meter = Some(Meter::new(now, done)),
        }
        self.elapsed_sec = self.meter.map(|m| m.elapsed_sec(now)).unwrap_or(0.0);
    }

    pub fn tick(&mut self, now: Instant) {
        if let Some(m) = self.meter {
            self.elapsed_sec = m.elapsed_sec(now);
        }
    }

    /// 작업 종료, 경과 시간 확정
    pub fn finish(&mut self, status: &str, message: String, now: Instant) {
        self.tick(now);
        self.phase = Phase::Done;
        self.result = Some((status.to_string(), message));
    }

    /// 상태 → DOM, 로그는 늘어난 줄만 추가하고 바닥에 붙어 있을 때만 따라간다
    pub fn render(&mut self, doc: &Document<'_>, lang: &str) {
        let el = |id: &str| doc.get_element_by_id(id);
        let running = self.phase == Phase::Running;
        let (cls, icon) = match (&self.result, running) {
            (Some((s, _)), false) => result_class(s),
            _ => ("busy", ""),
        };
        if let Some(status) = el("job-status") {
            for c in ["busy", "ok", "warn", "cancel", "err"] {
                status.class_list().set(c, c == cls);
            }
        }
        if let Some(ic) = el("job-icon") {
            ic.class_list().set("spin", running);
            let _ = ic.set_text_content(icon);
        }
        if let Some(msg) = el("job-msg") {
            let text = if running { self.title.clone() } else { self.result.as_ref().map(|r| r.1.clone()).unwrap_or_default() };
            let _ = msg.set_text_content(&text);
        }
        if let Some(b) = el("job-badge") {
            let _ = b.set_text_content(&self.badge);
            b.class_list().set("hidden", self.badge.is_empty() || !running);
        }
        if let Some(fill) = el("job-fill") {
            let _ = fill.set_attribute("style", &format!("width:{}%", self.percent));
            for c in ["warn", "cancel", "err"] {
                fill.class_list().set(c, c == cls);
            }
        }
        if let Some(p) = el("job-pct") {
            let _ = p.set_text_content(&format!("{}%", self.percent));
        }
        if let Some(b) = el("job-bytes") {
            let total = if self.total > 0 { format_size(self.total) } else { "—".to_string() };
            let _ = b.set_text_content(&format!("{} / {}", format_size(self.done), total));
        }
        if let Some(s) = el("job-speed") {
            let _ = s.set_text_content(&format_speed(self.meter.map(|m| m.bps).unwrap_or(0.0)));
            s.class_list().set("hidden", !running);
        }
        if let Some(tm) = el("job-times") {
            let elapsed = format_duration(Some(self.elapsed_sec));
            let text = if running {
                let eta = self.meter.and_then(|m| m.eta_sec(self.done, self.total));
                format!("{} {} · {} {}", t("progress.elapsed", lang), elapsed, t("progress.remaining", lang), format_duration(eta))
            } else {
                format!("{} {}", t("progress.elapsed", lang), elapsed)
            };
            let _ = tm.set_text_content(&text);
        }
        if let Some(f) = el("job-failed") {
            let _ = f.set_text_content(&tf("job.failedCount", lang, &[("count", &self.failed.to_string())]));
            f.class_list().set("hidden", self.failed == 0);
        }
        if let Some(opts) = el("job-options") {
            opts.class_list().set("hidden", !running);
        }
        if let (Some(log), Some(now)) = (el("job-log"), el("job-now")) {
            let (_, y) = log.scroll_offset();
            let (_, extent) = log.scroll_extent();
            let stick = extent - y - log.bounding_rect().h < 8.0;
            if self.rendered_log > self.log.len() {
                self.rendered_log = 0;
            }
            if self.rendered_log == 0 {
                for c in log.children().collect::<Vec<_>>() {
                    if c != now {
                        c.remove();
                    }
                }
            }
            for line in &self.log[self.rendered_log..] {
                if let (Ok(div), Ok(text)) = (doc.create_element("div"), doc.create_text(line)) {
                    let _ = div.set_attribute("class", "log-line");
                    let _ = div.append_child(text);
                    let _ = log.insert_before(div, Some(now));
                }
            }
            let grew = self.rendered_log != self.log.len();
            self.rendered_log = self.log.len();
            let cur = if self.current.is_empty() { t("progress.preparing", lang).to_string() } else { self.current.clone() };
            let _ = now.set_text_content(&cur);
            let _ = now.set_attribute("title", &cur);
            if grew && stick {
                let (_, extent) = log.scroll_extent();
                log.scroll_to(0.0, extent);
            }
        }
    }
}
