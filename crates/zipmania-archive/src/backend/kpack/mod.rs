//! 자체 엔진 KPack 백엔드, Windows/macOS, KPACK_EXTS 전담 (D3.32)
//! 형식 어댑터(arch) + 해제 수신자 하나(sink) + 7z/tar 만들기, 편집(write)
//! 미담당분(구조 손상, 못 여는 형식) → 자기 필드의 폴백(7z.dll)으로 위임, 판정은 arch::open 한 곳뿐

mod arch;
mod fmts;
mod sink;
mod write;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_sz;
#[cfg(test)]
mod tests_b;
#[cfg(test)]
mod tests_c;
#[cfg(test)]
mod tests_d;

use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use kpack_format::Error as KError;

use crate::error::ZipManiaError;
use crate::formats::ScanFn;
use crate::models::{ArchiveEntry, ScanEntry, TestEntry};

use super::{
    ArchiveBackend, CreateOptions, CreateResult, EditOptions, ExtractOptions, ExtractResult, MissingItem, MissingReason,
    Progress, ProgressFn,
};
use arch::{Arch, Opened};
use sink::{Disk, Mode, Sink};

/// KPack 백엔드
pub struct Kpack {
    fallback: Option<Box<dyn ArchiveBackend>>,
}

impl Default for Kpack {
    fn default() -> Self {
        Kpack::new()
    }
}

impl Kpack {
    /// 폴백 없이 생성, 미담당분 = unsupported 거부
    pub fn new() -> Self {
        Kpack { fallback: None }
    }

    /// 폴백 백엔드 주입 생성(7z.dll 백엔드)
    pub fn with_fallback(fallback: Box<dyn ArchiveBackend>) -> Self {
        Kpack { fallback: Some(fallback) }
    }

    /// 폴백 있으면 위임, 없으면 이유를 담은 오류
    fn fb(&self, why: &str) -> Result<&dyn ArchiveBackend, ZipManiaError> {
        self.fallback
            .as_deref()
            .ok_or_else(|| ZipManiaError::new("unsupported", format!("이 아카이브는 처리할 수 없습니다: {why}")))
    }

    /// 열기, 위임이면 Err(Ok(폴백)), 실패 = Err(Err(오류))
    fn open<'s>(&'s self, archive: &str, password: Option<&str>) -> Result<Box<dyn Arch>, Result<&'s dyn ArchiveBackend, ZipManiaError>> {
        match arch::open(archive, password) {
            Ok(Opened::Mine(a)) => Ok(a),
            Ok(Opened::Delegate(why)) => Err(self.fb(&why)),
            Err(e) => Err(Err(e)),
        }
    }
}

/// 위임 분기 매크로, 폴백이면 같은 호출을 넘김
macro_rules! open_or {
    ($self:ident, $archive:expr, $pw:expr, |$fb:ident| $call:expr, $wrap:expr) => {
        match $self.open($archive, $pw) {
            Ok(a) => a,
            Err(Ok($fb)) => return $call,
            Err(Err(e)) => return $wrap(e),
        }
    };
}

fn canceled_err() -> ZipManiaError {
    ZipManiaError::new("canceled", "작업을 취소했습니다.")
}

/// 해제 전역 오류 → ZipManiaError
fn global_err(e: KError, password: Option<&str>) -> ZipManiaError {
    match e {
        KError::NeedPassword | KError::WrongPassword | KError::Io(_) => arch::open_err(e, password),
        KError::Unsupported(w) => ZipManiaError::new("unsupported", format!("지원하지 않는 방식입니다: {w}")),
        e => ZipManiaError::new("corrupt", format!("아카이브가 손상되었습니다: {e}")),
    }
}

/// sink 에서 나온 io 오류(취소 표시 포함) 정리, Err = 실패로 끝낼 오류
fn settle(r: Result<(), KError>, sink: &mut Sink, password: Option<&str>) -> Result<(), ZipManiaError> {
    if sink.canceled {
        return Err(canceled_err());
    }
    if let Some(e) = sink.pw_error.take() {
        return Err(arch::open_err(e, password));
    }
    r.map_err(|e| global_err(e, password))
}

/// 내부 경로 → 파일 항목 번호
fn find(a: &dyn Arch, inner_path: &str) -> Result<usize, ZipManiaError> {
    let want = inner_path.replace('\\', "/");
    a.entries()
        .iter()
        .position(|e| !e.is_dir && e.path == want)
        .ok_or_else(|| ZipManiaError::new("not_found", "아카이브 안에서 해당 항목을 찾지 못했습니다."))
}

/// 하나만 고른 표
fn only(n: usize, i: usize) -> Option<Vec<bool>> {
    let mut v = vec![false; n];
    v[i] = true;
    Some(v)
}

/// 옛 인코딩 이름이 있는 아카이브의 현재 인코딩 (D3.25)
pub fn name_encoding(archive: &str) -> Option<crate::names::NameEnc> {
    match arch::open(archive, None) {
        Ok(Opened::Mine(a)) => a.name_encoding(),
        _ => None,
    }
}

/// 상세 테스트 마감, 끝까지 못 했거나 결과가 모자라면 corrupt (D3.5)
fn finish_test_report(completed: bool, expected: usize, report: Vec<TestEntry>) -> Result<Vec<TestEntry>, ZipManiaError> {
    if !completed {
        return Err(ZipManiaError::new("corrupt", "무결성 테스트를 끝까지 마치지 못했습니다."));
    }
    if report.len() < expected {
        return Err(ZipManiaError::new(
            "corrupt",
            format!("일부 항목을 검사하지 못했습니다({}/{} 항목).", report.len(), expected),
        ));
    }
    Ok(report)
}

impl ArchiveBackend for Kpack {
    fn id(&self) -> &'static str {
        "kpack"
    }

    fn read_exts(&self) -> &'static [&'static str] {
        crate::formats::KPACK_EXTS
    }

    fn write_exts(&self) -> &'static [&'static str] {
        &["7z", "tar"]
    }

    /// 확장자 미상 = 머리 서명으로 판정, 모르면 폴백(7z.dll) (D3.35)
    fn accepts_unknown(&self) -> bool {
        true
    }

    fn list(&self, archive: &str, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        let a = open_or!(self, archive, password, |fb| fb.list(archive, password), Err);
        Ok(a.entries()
            .iter()
            .map(|e| ArchiveEntry {
                path: e.path.clone(),
                size: e.size,
                packed_size: e.packed,
                modified: e.mtime.map(|ft| crate::times::filetime_to_local_string(ft as i64)).unwrap_or_default(),
                is_dir: e.is_dir,
                crc: e.crc.map(|c| format!("{c:08X}")),
            })
            .collect())
    }

    fn extract(&self, opts: &ExtractOptions, on_progress: &mut ProgressFn<'_>, cancel: Arc<AtomicBool>) -> ExtractResult {
        let pw = opts.password.as_deref();
        let a = open_or!(self, &opts.archive, pw, |fb| fb.extract(opts, on_progress, cancel), ExtractResult::Failed);
        let dest = Path::new(&opts.dest);
        if let Err(e) = std::fs::create_dir_all(dest) {
            return ExtractResult::Failed(ZipManiaError::new("io_error", format!("대상 폴더를 만들지 못했습니다: {e}")));
        }
        let decisions = opts.decisions.iter().map(|(k, v)| (k.replace('\\', "/"), *v)).collect();
        let mode = Mode::Disk(Disk { dest: dest.to_path_buf(), keep_paths: opts.keep_paths, overwrite: opts.overwrite, decisions });
        let ents = a.entries();
        let mut sink = Sink::new(ents, sink::select(ents, &opts.selected), mode, &cancel, Some(on_progress));
        let r = a.extract(&opts.archive, pw, &mut sink);
        sink.apply_dir_times();
        if let Err(e) = settle(r, &mut sink, pw) {
            return if e.code == "canceled" { ExtractResult::canceled() } else { ExtractResult::Failed(e) };
        }
        let total: u64 = ents.iter().map(|e| e.size).sum();
        let mut missing: Vec<MissingItem> =
            sink.unsafe_paths.iter().map(|p| MissingItem::new(p, MissingReason::UnsafePath)).collect();
        missing.append(&mut sink.missing);
        drop(sink);
        on_progress(Progress::finished(total));
        ExtractResult::finish(missing)
    }

    fn create(&self, opts: &CreateOptions, on_progress: &mut ProgressFn<'_>, cancel: Arc<AtomicBool>) -> CreateResult {
        write::create(opts, on_progress, &cancel)
    }

    fn edit(&self, opts: &EditOptions, on_progress: &mut ProgressFn<'_>, cancel: Arc<AtomicBool>) -> CreateResult {
        write::edit(opts, on_progress, &cancel)
    }

    fn test(&self, archive: &str, password: Option<&str>) -> Result<(), ZipManiaError> {
        let a = open_or!(self, archive, password, |fb| fb.test(archive, password), Err);
        let cancel = AtomicBool::new(false);
        let mut sink = Sink::new(a.entries(), None, Mode::Test(Vec::new()), &cancel, None);
        let r = a.extract(archive, password, &mut sink);
        settle(r, &mut sink, password)?;
        let Mode::Test(report) = std::mem::replace(&mut sink.mode, Mode::Test(Vec::new())) else { unreachable!() };
        let report = finish_test_report(true, a.entries().len(), report)?;
        if report.iter().any(|t| !t.ok) {
            return Err(ZipManiaError::new("corrupt", "무결성 테스트에 실패했습니다."));
        }
        Ok(())
    }

    fn test_report(
        &self,
        archive: &str,
        password: Option<&str>,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<TestEntry>, ZipManiaError> {
        let a = open_or!(self, archive, password, |fb| fb.test_report(archive, password, on_progress, cancel), Err);
        let n = a.entries().len();
        let mut sink = Sink::new(a.entries(), None, Mode::Test(Vec::new()), &cancel, Some(on_progress));
        let r = a.extract(archive, password, &mut sink);
        if sink.canceled {
            return Err(ZipManiaError::new("canceled", "테스트를 취소했습니다."));
        }
        if let Some(e) = sink.pw_error.take() {
            return Err(arch::open_err(e, password));
        }
        let completed = match r {
            Ok(()) => true,
            Err(e @ (KError::NeedPassword | KError::WrongPassword | KError::Io(_))) => return Err(arch::open_err(e, password)),
            Err(_) => false,
        };
        let Mode::Test(report) = std::mem::replace(&mut sink.mode, Mode::Test(Vec::new())) else { unreachable!() };
        finish_test_report(completed, n, report)
    }

    fn scan_report(
        &self,
        archive: &str,
        password: Option<&str>,
        max_size: u64,
        scan: ScanFn,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<ScanEntry>, ZipManiaError> {
        let a = match self.open(archive, password) {
            Ok(a) => a,
            Err(Ok(fb)) => return fb.scan_report(archive, password, max_size, scan, on_progress, cancel),
            Err(Err(e)) => return Err(e),
        };
        let ents = a.entries();
        let mode = Mode::Scan { max: max_size, scan, out: Vec::new() };
        let mut sink = Sink::new(ents, None, mode, &cancel, Some(on_progress));
        let r = a.extract(archive, password, &mut sink);
        if sink.canceled {
            return Err(ZipManiaError::new("canceled", "검사를 취소했습니다."));
        }
        if let Some(e) = sink.pw_error.take() {
            return Err(arch::open_err(e, password));
        }
        let global = match r {
            Ok(()) => false,
            Err(e @ (KError::NeedPassword | KError::WrongPassword)) => return Err(arch::open_err(e, password)),
            Err(_) => true,
        };
        let seen = std::mem::take(&mut sink.seen);
        let Mode::Scan { out: mut report, .. } = std::mem::replace(&mut sink.mode, Mode::Test(Vec::new())) else { unreachable!() };
        // 결과 없는 항목 = 검사하지 못함, 인덱스로 셈 (D3.5)
        for (i, e) in ents.iter().enumerate() {
            if !e.is_dir && !seen[i] {
                report.push(ScanEntry { path: e.path.clone(), is_dir: false, size: e.size, status: "error".into() });
            }
        }
        if global {
            if report.is_empty() {
                return Err(ZipManiaError::new("corrupt", "아카이브를 읽지 못해 검사하지 못했습니다."));
            }
            report.push(ScanEntry {
                path: format!("({archive} — 아카이브 오류로 끝까지 검사하지 못함)"),
                is_dir: false,
                size: 0,
                status: "error".into(),
            });
        }
        Ok(report)
    }

    fn read_entry_to_memory(&self, archive: &str, inner_path: &str, password: Option<&str>) -> Result<Vec<u8>, ZipManiaError> {
        let a = open_or!(self, archive, password, |fb| fb.read_entry_to_memory(archive, inner_path, password), Err);
        let i = find(a.as_ref(), inner_path)?;
        let cancel = AtomicBool::new(false);
        let mode = Mode::Mem { limit: crate::formats::MAX_MEMORY_ENTRY_BYTES, out: Vec::new(), over: false };
        let mut sink = Sink::new(a.entries(), only(a.entries().len(), i), mode, &cancel, None);
        let r = a.extract(archive, password, &mut sink);
        if let Mode::Mem { over: true, .. } = sink.mode {
            if let Some(e) = sink.pw_error.take() {
                return Err(arch::open_err(e, password));
            }
            return Err(ZipManiaError::new("corrupt", "항목을 읽지 못했거나 메모리 상한을 넘습니다."));
        }
        settle(r, &mut sink, password)?;
        let Mode::Mem { out, .. } = std::mem::replace(&mut sink.mode, Mode::Test(Vec::new())) else { unreachable!() };
        Ok(out)
    }

    /// 드래그, 더블클릭 실행용 단일 항목 추출, 디스크 경로라 크기 상한 미적용
    fn extract_entry_to_file(&self, archive: &str, inner_path: &str, dest_file: &Path, password: Option<&str>) -> Result<(), ZipManiaError> {
        let a = open_or!(self, archive, password, |fb| fb.extract_entry_to_file(archive, inner_path, dest_file, password), Err);
        let i = find(a.as_ref(), inner_path)?;
        if let Some(parent) = dest_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let cancel = AtomicBool::new(false);
        let mut sink = Sink::new(a.entries(), only(a.entries().len(), i), Mode::File(dest_file.to_path_buf()), &cancel, None);
        let r = a.extract(archive, password, &mut sink);
        settle(r, &mut sink, password)?;
        if let Some(m) = sink.missing.first() {
            return Err(ZipManiaError::new(
                if m.reason == MissingReason::Read { "corrupt" } else { "output_error" },
                format!("항목을 풀지 못했습니다({}): {:?} {}", m.path, m.reason, m.detail.clone().unwrap_or_default()),
            ));
        }
        Ok(())
    }

    /// Shell DnD 지연 렌더링용, 임시 파일 없이 writer 로
    fn extract_entry_to_writer(
        &self,
        archive: &str,
        inner_path: &str,
        mut writer: Box<dyn Write + Send>,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let a = match self.open(archive, password) {
            Ok(a) => a,
            Err(Ok(fb)) => return fb.extract_entry_to_writer(archive, inner_path, writer, password),
            Err(Err(e)) => return Err(e),
        };
        let i = find(a.as_ref(), inner_path)?;
        let cancel = AtomicBool::new(false);
        {
            let mut sink = Sink::new(a.entries(), only(a.entries().len(), i), Mode::Writer(&mut *writer), &cancel, None);
            let r = a.extract(archive, password, &mut sink);
            settle(r, &mut sink, password)?;
            if let Some(m) = sink.missing.first() {
                return Err(ZipManiaError::new("corrupt", format!("항목을 풀지 못했습니다({}): {}", m.path, m.detail.clone().unwrap_or_default())));
            }
        }
        writer
            .flush()
            .map_err(|e| ZipManiaError::new("io_error", format!("파일을 쓰지 못했습니다: {e}")))?;
        Ok(())
    }
}
