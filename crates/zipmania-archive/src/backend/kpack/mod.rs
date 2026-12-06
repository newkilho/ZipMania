//! xz 백엔드, 자체 엔진 KPack, Windows/macOS, xz/txz 전담 (D3.32)
//! 미담당분(BCJ/Delta 필터, 구조 손상, 잘린 파일) → 자기 필드의 폴백(7z.dll)으로 위임
//! 판정은 open 한 곳에서만, super::Router 에 폴백 추가 금지

#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use kpack_format::{Error as KError, Limits, ParOptions};

use crate::crc32::Crc32;
use crate::error::ZipManiaError;
use crate::formats::{unique_path, OverwriteMode, ScanFn};
use crate::models::{ArchiveEntry, ScanEntry, TestEntry};

use super::{
    ArchiveBackend, CreateOptions, CreateResult, ExtractOptions, ExtractResult, MissingItem,
    MissingReason, Progress, ProgressFn,
};

/// 병렬 해제 중 블록 메모리 어림 상한
const PAR_MEMORY: u64 = 512 << 20;

/// xz 직접 처리 백엔드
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

    /// 폴백 있으면 위임, 없으면 이유를 담은 unsupported 오류
    fn fb(&self, why: &str) -> Result<&dyn ArchiveBackend, ZipManiaError> {
        self.fallback.as_deref().ok_or_else(|| {
            ZipManiaError::new("unsupported", format!("이 xz 는 처리할 수 없습니다: {why}"))
        })
    }
}

/// 열린 xz, 항목 하나(이름 = 아카이브 이름에서 유도)
struct Xz {
    file: File,
    name: String,
    size: u64,
    packed: u64,
}

/// 열기 결과, 직접 담당 또는 이유와 함께 위임
enum Opened {
    Mine(Xz),
    Delegate(String),
}

/// 구조 확인 후 전담 가능한지 판정, 판정 지점은 여기 한 곳뿐
fn open(archive: &str) -> Result<Opened, ZipManiaError> {
    let mut file = File::open(archive)
        .map_err(|e| ZipManiaError::new("io_error", format!("아카이브를 열지 못했습니다: {e}")))?;
    let packed = file.metadata().map(|m| m.len()).unwrap_or(0);
    match kpack_format::probe_xz(&mut file) {
        Ok(info) => Ok(Opened::Mine(Xz {
            file,
            name: crate::formats::derived_entry_name(archive),
            size: info.size,
            packed,
        })),
        Err(KError::Io(e)) => Err(ZipManiaError::new(
            "io_error",
            format!("아카이브를 읽지 못했습니다: {e}"),
        )),
        Err(e) => Ok(Opened::Delegate(e.to_string())),
    }
}

/// 해제 중 오류 → ZipManiaError
fn map_read(e: std::io::Error) -> ZipManiaError {
    match KError::from_io_ref(&e) {
        Some(KError::Unsupported(_) | KError::MemoryLimit { .. } | KError::OutOfMemory { .. }) => {
            ZipManiaError::new("unsupported", format!("이 xz 는 풀 수 없습니다: {e}"))
        }
        Some(KError::Io(_)) | None => {
            ZipManiaError::new("io_error", format!("아카이브를 읽지 못했습니다: {e}"))
        }
        Some(_) => ZipManiaError::new("corrupt", format!("xz 데이터가 손상되었습니다: {e}")),
    }
}

fn canceled_err() -> ZipManiaError {
    ZipManiaError::new("canceled", "작업을 취소했습니다.")
}

/// 해제 → sink, 반환 = 기록 바이트, limit != 0 이면 실제 출력 바이트로 판정 (D3.5)
/// on_done = 누적 바이트, 조각마다
fn decode_to(
    xz: Xz,
    limit: u64,
    cancel: &AtomicBool,
    sink: &mut dyn Write,
    on_done: &mut dyn FnMut(u64),
) -> Result<u64, ZipManiaError> {
    let opt = ParOptions { max_memory: PAR_MEMORY, ..ParOptions::default() };
    let mut dec = kpack_format::open_xz(xz.file, opt, Limits::default())
        .map_err(|e| map_read(e.into()))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(canceled_err());
        }
        let n = dec.read(&mut buf).map_err(map_read)?;
        if n == 0 {
            return Ok(done);
        }
        done += n as u64;
        if limit != 0 && done > limit {
            return Err(ZipManiaError::new(
                "corrupt",
                format!("해제 크기 상한을 넘습니다({limit} 이상)"),
            ));
        }
        sink.write_all(&buf[..n])
            .map_err(|e| ZipManiaError::new("io_error", format!("파일을 쓰지 못했습니다: {e}")))?;
        on_done(done);
    }
}

/// 항목 → 메모리, limit = 실제 출력 상한
fn decode_to_vec(xz: Xz, limit: u64) -> Result<Vec<u8>, ZipManiaError> {
    let mut out = Vec::with_capacity(xz.size.min(limit).min(64 << 20) as usize);
    decode_to(xz, limit, &AtomicBool::new(false), &mut out, &mut |_| {})?;
    Ok(out)
}

/// 선택 범위에 항목이 드는가, 비면 전체
fn in_scope(name: &str, selected: &[String]) -> bool {
    selected.is_empty() || selected.iter().any(|s| s.replace('\\', "/") == name)
}

/// 내부 경로 → 항목, 다르면 not_found
fn find(xz: &Xz, inner_path: &str) -> Result<(), ZipManiaError> {
    if inner_path.replace('\\', "/") == xz.name {
        Ok(())
    } else {
        Err(ZipManiaError::new("not_found", "아카이브 안에서 해당 항목을 찾지 못했습니다."))
    }
}

/// 항목 → 파일, StagedFile 경유, 크기 대조 후 이동 (D3.5)
fn write_staged(
    xz: Xz,
    target: &Path,
    cancel: &AtomicBool,
    on_done: &mut dyn FnMut(u64),
) -> Result<Result<(), (MissingReason, String)>, ZipManiaError> {
    let size = xz.size;
    let (f, staged) = crate::outfile::StagedFile::create(target).map_err(|e| {
        ZipManiaError::new("io_error", format!("파일을 만들지 못했습니다({}): {e}", target.display()))
    })?;
    let mut out = std::io::BufWriter::with_capacity(1 << 20, f);
    let wrote = match decode_to(xz, 0, cancel, &mut out, on_done).and_then(|n| {
        out.flush()
            .map_err(|e| ZipManiaError::new("io_error", format!("파일을 쓰지 못했습니다: {e}")))?;
        Ok(n)
    }) {
        Ok(n) => n,
        Err(e) => {
            drop(out);
            staged.abort();
            return Err(e);
        }
    };
    drop(out);
    if wrote != size {
        staged.abort();
        return Ok(Err((MissingReason::SizeMismatch, format!("{wrote} / {size}"))));
    }
    staged.commit()?;
    Ok(Ok(()))
}

impl ArchiveBackend for Kpack {
    fn id(&self) -> &'static str {
        "kpack"
    }

    fn read_exts(&self) -> &'static [&'static str] {
        crate::formats::KPACK_EXTS
    }

    fn write_exts(&self) -> &'static [&'static str] {
        &[]
    }

    fn list(&self, archive: &str, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => return self.fb(&why)?.list(archive, password),
        };
        Ok(vec![ArchiveEntry {
            path: xz.name,
            size: xz.size,
            packed_size: xz.packed,
            modified: String::new(),
            is_dir: false,
            crc: None,
        }])
    }

    fn extract(
        &self,
        opts: &ExtractOptions,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> ExtractResult {
        let xz = match open(&opts.archive) {
            Ok(Opened::Mine(x)) => x,
            Ok(Opened::Delegate(why)) => {
                return match self.fb(&why) {
                    Ok(b) => b.extract(opts, on_progress, cancel),
                    Err(e) => ExtractResult::Failed(e),
                }
            }
            Err(e) => return ExtractResult::Failed(e),
        };
        let name = xz.name.clone();
        let total = xz.size;
        if !in_scope(&name, &opts.selected) {
            return ExtractResult::finish(Vec::new());
        }
        let dest = Path::new(&opts.dest);
        if let Err(e) = std::fs::create_dir_all(dest) {
            return ExtractResult::Failed(ZipManiaError::new(
                "io_error",
                format!("대상 폴더를 만들지 못했습니다: {e}"),
            ));
        }
        let target = match crate::paths::sanitize(&name)
            .and_then(|r| crate::paths::resolve_under(dest, &r))
        {
            Ok(t) => t,
            Err(e) => return ExtractResult::Failed(e),
        };
        let target = if target.exists() {
            match opts.decisions.get(&name).copied().unwrap_or(opts.overwrite) {
                OverwriteMode::Skip => return ExtractResult::finish(Vec::new()),
                OverwriteMode::Rename => unique_path(&target),
                OverwriteMode::Overwrite => target,
            }
        } else {
            target
        };

        on_progress(Progress::new(0, total, Some(name.clone())));
        let r = write_staged(xz, &target, &cancel, &mut |done| {
            on_progress(Progress::new(done, total, Some(name.clone())))
        });
        let missing = match r {
            Ok(Ok(())) => Vec::new(),
            Ok(Err((reason, detail))) => vec![MissingItem::detailed(&name, reason, detail)],
            Err(_) if cancel.load(Ordering::Relaxed) => return ExtractResult::canceled(),
            Err(e) if e.code == "corrupt" || e.code == "unsupported" => {
                vec![MissingItem::detailed(&name, MissingReason::Read, e.message)]
            }
            Err(e) => return ExtractResult::Failed(e),
        };
        on_progress(Progress::finished(total));
        ExtractResult::finish(missing)
    }

    fn create(
        &self,
        opts: &CreateOptions,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> CreateResult {
        match self.fb("xz 생성") {
            Ok(b) => b.create(opts, on_progress, cancel),
            Err(e) => CreateResult::Failed(e),
        }
    }

    fn test(&self, archive: &str, password: Option<&str>) -> Result<(), ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => return self.fb(&why)?.test(archive, password),
        };
        decode_to(xz, 0, &AtomicBool::new(false), &mut std::io::sink(), &mut |_| {}).map(|_| ())
    }

    fn test_report(
        &self,
        archive: &str,
        password: Option<&str>,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<TestEntry>, ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => {
                return self.fb(&why)?.test_report(archive, password, on_progress, cancel)
            }
        };
        let name = xz.name.clone();
        let total = xz.size;
        on_progress(Progress::new(0, total, Some(name.clone())));
        let mut crc = Crc32::new();
        let mut sink = CrcSink(&mut crc);
        let r = decode_to(xz, 0, &cancel, &mut sink, &mut |done| {
            on_progress(Progress::new(done, total, Some(name.clone())))
        });
        let ok = match r {
            Ok(n) => n == total,
            Err(_) if cancel.load(Ordering::Relaxed) => return Err(canceled_err()),
            Err(e) if e.code == "corrupt" || e.code == "unsupported" => false,
            Err(e) => return Err(e),
        };
        on_progress(Progress::finished(total));
        Ok(vec![TestEntry {
            path: name,
            is_dir: false,
            expected_crc: None,
            actual_crc: ok.then(|| crc.finalize()),
            ok,
        }])
    }

    fn scan_report(
        &self,
        archive: &str,
        password: Option<&str>,
        max_size: u64,
        mut scan: ScanFn,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<ScanEntry>, ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => {
                return self
                    .fb(&why)?
                    .scan_report(archive, password, max_size, scan, on_progress, cancel)
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(canceled_err());
        }
        let name = xz.name.clone();
        let size = xz.size;
        on_progress(Progress::new(0, 1, Some(name.clone())));
        // 상한 초과 = 미검사, 상한은 실제 출력에도 적용 (D3.5)
        let status = if max_size != 0 && size >= max_size {
            "skipped".to_string()
        } else {
            match decode_to_vec(xz, max_size.max(1)) {
                Ok(bytes) => scan(&name, &bytes),
                Err(e) if e.code == "io_error" => return Err(e),
                Err(_) => "error".to_string(),
            }
        };
        on_progress(Progress::finished(1));
        Ok(vec![ScanEntry { path: name, is_dir: false, size, status }])
    }

    fn read_entry_to_memory(
        &self,
        archive: &str,
        inner_path: &str,
        password: Option<&str>,
    ) -> Result<Vec<u8>, ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => {
                return self.fb(&why)?.read_entry_to_memory(archive, inner_path, password)
            }
        };
        find(&xz, inner_path)?;
        decode_to_vec(xz, crate::formats::MAX_MEMORY_ENTRY_BYTES)
    }

    /// 드래그, 더블클릭 실행용 단일 항목 추출, 디스크 경로라 크기 상한 미적용
    fn extract_entry_to_file(
        &self,
        archive: &str,
        inner_path: &str,
        dest_file: &Path,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => {
                return self
                    .fb(&why)?
                    .extract_entry_to_file(archive, inner_path, dest_file, password)
            }
        };
        find(&xz, inner_path)?;
        match write_staged(xz, dest_file, &AtomicBool::new(false), &mut |_| {})? {
            Ok(()) => Ok(()),
            Err((_, detail)) => Err(ZipManiaError::new(
                "corrupt",
                format!("목록과 다른 크기가 나왔습니다({detail})"),
            )),
        }
    }

    /// Shell DnD 지연 렌더링용, 임시 파일 없이 writer 로
    fn extract_entry_to_writer(
        &self,
        archive: &str,
        inner_path: &str,
        mut writer: Box<dyn Write + Send>,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let xz = match open(archive)? {
            Opened::Mine(x) => x,
            Opened::Delegate(why) => {
                return self
                    .fb(&why)?
                    .extract_entry_to_writer(archive, inner_path, writer, password)
            }
        };
        find(&xz, inner_path)?;
        decode_to(xz, 0, &AtomicBool::new(false), &mut writer, &mut |_| {})?;
        writer
            .flush()
            .map_err(|e| ZipManiaError::new("io_error", format!("파일을 쓰지 못했습니다: {e}")))
    }
}

/// CRC 만 계산하는 Write
struct CrcSink<'a>(&'a mut Crc32);

impl Write for CrcSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
