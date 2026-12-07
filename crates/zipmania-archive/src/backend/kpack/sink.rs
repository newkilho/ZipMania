//! 해제 수신자 하나 — 디스크 해제, 무결성 보고, 바이러스 검사, 메모리, 단일 파일, writer (D3.5, D3.32)
//! 디스크 = StagedFile 경유, 크기 대조 후 이동, 경로 = crate::paths, 실패 항목 = 누락 기록

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use kpack_format::{Error as KError, SzSink};

use crate::backend::{MissingItem, MissingReason, Progress, ProgressFn};
use crate::crc32::Crc32;
use crate::formats::{OverwriteMode, ScanFn};
use crate::models::{ScanEntry, TestEntry};

use super::arch::Ent;

/// 디스크 해제 설정
pub(super) struct Disk {
    pub dest: PathBuf,
    pub keep_paths: bool,
    pub overwrite: OverwriteMode,
    pub decisions: HashMap<String, OverwriteMode>,
}

/// 수신 방식
pub(super) enum Mode<'a> {
    Disk(Disk),
    File(PathBuf),
    Test(Vec<TestEntry>),
    Scan { max: u64, scan: ScanFn, out: Vec<ScanEntry> },
    Mem { limit: u64, out: Vec<u8>, over: bool },
    Writer(&'a mut dyn Write),
}

/// 처리 중 항목
enum Cur {
    None,
    Skip,
    Staged { out: io::BufWriter<std::fs::File>, staged: crate::outfile::StagedFile, wrote: u64, failed: Option<io::Error> },
    Crc(Crc32),
    Scan(Vec<u8>, bool),
    Pass,
}

pub(super) struct Sink<'a, 'p> {
    ents: &'a [Ent],
    want: Vec<bool>,
    pub mode: Mode<'a>,
    cur: Cur,
    cur_idx: usize,
    cancel: &'a AtomicBool,
    progress: Option<&'a mut ProgressFn<'p>>,
    done: u64,
    total: u64,
    pub canceled: bool,
    pub pw_error: Option<KError>,
    pub missing: Vec<MissingItem>,
    pub unsafe_paths: Vec<String>,
    pub results: usize,
    pub seen: Vec<bool>,
    dir_times: crate::stamp::DirTimes,
}

/// 취소 io 오류
fn canceled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "canceled")
}

/// 암호 관련 오류
fn is_pw(e: &KError) -> bool {
    matches!(e, KError::NeedPassword | KError::WrongPassword)
}

/// 항목 바깥 오류 복제(KError 는 Clone 아님)
fn dup(e: &KError) -> KError {
    match e {
        KError::NeedPassword => KError::NeedPassword,
        _ => KError::WrongPassword,
    }
}

impl<'a, 'p> Sink<'a, 'p> {
    /// want = 고른 항목(None = 전체)
    pub fn new(ents: &'a [Ent], want: Option<Vec<bool>>, mode: Mode<'a>, cancel: &'a AtomicBool, progress: Option<&'a mut ProgressFn<'p>>) -> Self {
        let want = want.unwrap_or_else(|| vec![true; ents.len()]);
        let total = ents.iter().zip(&want).filter(|(e, w)| **w && !e.is_dir).map(|(e, _)| e.size).sum();
        Sink {
            ents,
            want,
            mode,
            cur: Cur::None,
            cur_idx: 0,
            cancel,
            progress,
            done: 0,
            total,
            canceled: false,
            pw_error: None,
            missing: Vec::new(),
            unsafe_paths: Vec::new(),
            results: 0,
            seen: vec![false; ents.len()],
            dir_times: crate::stamp::DirTimes::default(),
        }
    }

    fn check_cancel(&mut self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            self.canceled = true;
            return Err(canceled());
        }
        Ok(())
    }

    fn report(&mut self, file: Option<&str>) {
        let (done, total) = (self.done, self.total);
        if let Some(p) = self.progress.as_mut() {
            p(Progress::new(done, total, file.map(str::to_string)));
        }
    }

    fn fail(&mut self, i: usize, reason: MissingReason, detail: impl std::fmt::Display) {
        self.missing.push(MissingItem::detailed(&self.ents[i].path, reason, detail.to_string()));
    }

    /// 폴더 시각 적용, 파일 이동이 다 끝난 뒤 (D3.24)
    pub fn apply_dir_times(&mut self) {
        std::mem::take(&mut self.dir_times).apply();
    }

    /// 디스크 해제 항목 시작 → Cur
    fn start_disk(&mut self, i: usize) -> Cur {
        let ents = self.ents;
        let e = &ents[i];
        let Mode::Disk(d) = &self.mode else { return Cur::Skip };
        let keep = d.keep_paths;
        let decision = d.decisions.get(&e.path).copied().unwrap_or(d.overwrite);
        let name = if keep { e.path.clone() } else { e.path.rsplit('/').next().unwrap_or(&e.path).to_string() };
        let target = match crate::paths::sanitize(&name).and_then(|r| crate::paths::resolve_under(&d.dest, &r)) {
            Ok(t) => t,
            Err(_) => {
                self.unsafe_paths.push(e.path.clone());
                return Cur::Skip;
            }
        };
        let mtime = e.mtime.and_then(|ft| crate::stamp::from_filetime(ft as i64));
        if e.is_dir {
            if let Err(err) = std::fs::create_dir_all(&target) {
                self.fail(i, MissingReason::CreateDir, err);
            } else if keep {
                self.dir_times.push(&target, mtime);
            }
            return Cur::Pass;
        }
        let target = if target.exists() {
            match decision {
                OverwriteMode::Skip => return Cur::Skip,
                OverwriteMode::Rename => crate::formats::unique_path(&target),
                OverwriteMode::Overwrite => target,
            }
        } else {
            target
        };
        if let Some(parent) = target.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                self.fail(i, MissingReason::CreateDir, err);
                return Cur::Skip;
            }
        }
        self.staged(i, &target, mtime)
    }

    /// 임시 파일 열기, 실패 = 누락 기록
    fn staged(&mut self, i: usize, target: &Path, mtime: Option<std::time::SystemTime>) -> Cur {
        match crate::outfile::StagedFile::create(target) {
            Ok((f, mut staged)) => {
                staged.set_mtime(mtime);
                Cur::Staged { out: io::BufWriter::with_capacity(1 << 20, f), staged, wrote: 0, failed: None }
            }
            Err(err) => {
                self.fail(i, MissingReason::CreateFile, err);
                Cur::Skip
            }
        }
    }

    /// 임시 파일 마감, 성공 + 크기 일치일 때만 이동 (D3.5)
    fn settle(&mut self, i: usize, cur: Cur, result: &Result<(), KError>) {
        let Cur::Staged { out, staged, wrote, failed } = cur else { return };
        let flushed = out.into_inner().map(drop).map_err(|e| e.into_error());
        if let Some(err) = failed.or(flushed.err()) {
            staged.abort();
            self.fail(i, MissingReason::Write, err);
            return;
        }
        if let Err(err) = result {
            staged.abort();
            if !is_pw(err) {
                self.fail(i, MissingReason::Read, err);
            }
            return;
        }
        let ents = self.ents;
        let e = &ents[i];
        if e.size_known && wrote != e.size {
            staged.abort();
            self.fail(i, MissingReason::SizeMismatch, format!("{wrote} / {}", e.size));
            return;
        }
        if let Err(err) = staged.commit() {
            self.fail(i, MissingReason::Commit, err.message);
        }
    }
}

impl SzSink for Sink<'_, '_> {
    fn wanted(&mut self, i: usize) -> bool {
        if !self.want.get(i).copied().unwrap_or(false) {
            return false;
        }
        let ents = self.ents;
        let e = &ents[i];
        match &mut self.mode {
            Mode::Scan { max, out, .. } if !e.is_dir && *max != 0 && e.size_known && e.size >= *max => {
                out.push(ScanEntry { path: e.path.clone(), is_dir: false, size: e.size, status: "skipped".into() });
                self.results += 1;
                self.seen[i] = true;
                false
            }
            Mode::Scan { .. } | Mode::Mem { .. } | Mode::File(_) | Mode::Writer(_) => !e.is_dir,
            _ => true,
        }
    }

    fn start(&mut self, i: usize) -> io::Result<()> {
        self.check_cancel()?;
        self.cur_idx = i;
        let path = self.ents[i].path.clone();
        self.report(Some(&path));
        if let Mode::Disk(_) = self.mode {
            self.cur = self.start_disk(i);
            return Ok(());
        }
        self.cur = match &mut self.mode {
            Mode::Disk(_) => Cur::Skip,
            Mode::File(p) => {
                let p = p.clone();
                let mtime = self.ents[i].mtime.and_then(|ft| crate::stamp::from_filetime(ft as i64));
                match crate::outfile::StagedFile::create(&p) {
                    Ok((f, mut staged)) => {
                        staged.set_mtime(mtime);
                        Cur::Staged { out: io::BufWriter::with_capacity(1 << 20, f), staged, wrote: 0, failed: None }
                    }
                    Err(e) => return Err(e),
                }
            }
            Mode::Test(_) => Cur::Crc(Crc32::new()),
            Mode::Scan { .. } => Cur::Scan(Vec::new(), false),
            Mode::Mem { .. } | Mode::Writer(_) => Cur::Pass,
        };
        Ok(())
    }

    fn data(&mut self, buf: &[u8]) -> io::Result<()> {
        self.check_cancel()?;
        self.done += buf.len() as u64;
        match &mut self.cur {
            Cur::Staged { out, wrote, failed, .. } => {
                *wrote += buf.len() as u64;
                if failed.is_none() {
                    if let Err(e) = out.write_all(buf) {
                        *failed = Some(e);
                    }
                }
            }
            Cur::Crc(c) => c.update(buf),
            Cur::Scan(v, over) => {
                let Mode::Scan { max, .. } = &self.mode else { unreachable!() };
                if *max != 0 && (v.len() + buf.len()) as u64 >= *max {
                    *over = true;
                } else if !*over {
                    v.extend_from_slice(buf);
                }
            }
            Cur::Pass => match &mut self.mode {
                Mode::Mem { limit, out, over } => {
                    if (out.len() + buf.len()) as u64 > *limit {
                        *over = true;
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "memory limit"));
                    }
                    out.extend_from_slice(buf);
                }
                Mode::Writer(w) => w.write_all(buf)?,
                _ => {}
            },
            Cur::None | Cur::Skip => {}
        }
        if self.done >> 20 != (self.done - buf.len() as u64) >> 20 {
            let path = self.ents[self.cur_idx].path.clone();
            self.report(Some(&path));
        }
        Ok(())
    }

    fn finish(&mut self, i: usize, result: Result<(), KError>) -> io::Result<()> {
        self.results += 1;
        self.seen[i] = true;
        if let Err(e) = &result {
            if is_pw(e) && self.pw_error.is_none() {
                self.pw_error = Some(dup(e));
            }
        }
        let cur = std::mem::replace(&mut self.cur, Cur::None);
        let ents = self.ents;
        let e = &ents[i];
        if let Cur::Staged { .. } = cur {
            self.settle(i, cur, &result);
            return Ok(());
        }
        match (&mut self.mode, cur) {
            (Mode::Test(out), c) => {
                let actual = match (c, &result) {
                    (Cur::Crc(c), Ok(())) if !e.is_dir => Some(c.finalize()),
                    _ => None,
                };
                out.push(TestEntry { path: e.path.clone(), is_dir: e.is_dir, expected_crc: e.crc, actual_crc: actual, ok: result.is_ok() });
            }
            (Mode::Scan { scan, out, .. }, Cur::Scan(data, over)) => {
                let status = if result.is_err() || over { "error".to_string() } else { scan(&e.path, &data) };
                let size = if e.size_known { e.size } else { data.len() as u64 };
                out.push(ScanEntry { path: e.path.clone(), is_dir: false, size, status });
            }
            (Mode::Mem { over, .. }, _) if result.is_err() => *over = true,
            _ => {}
        }
        if let (Mode::Writer(_), Err(err)) = (&self.mode, &result) {
            if !is_pw(err) {
                self.fail(i, MissingReason::Read, err);
            }
        }
        Ok(())
    }
}

/// 선택 경로 → 고른 항목 표, 폴더 = 하위 포함, 비면 None(전체)
pub(super) fn select(ents: &[Ent], selected: &[String]) -> Option<Vec<bool>> {
    if selected.is_empty() {
        return None;
    }
    let sel: HashSet<String> = selected.iter().map(|s| s.replace('\\', "/").trim_end_matches('/').to_string()).collect();
    Some(
        ents.iter()
            .map(|e| {
                let mut p = e.path.as_str();
                loop {
                    if sel.contains(p) {
                        return true;
                    }
                    match p.rfind('/') {
                        Some(k) => p = &p[..k],
                        None => return false,
                    }
                }
            })
            .collect(),
    )
}
