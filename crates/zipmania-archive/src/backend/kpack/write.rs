//! 7z, tar 만들기와 편집 — 산출 = 임시 파일(TmpPath) 또는 분할(VolumeSet), 성공 시에만 이동 (D3.5, D3.32)

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kpack_format::{Error as KError, SevenZ, SzEdit, SzNewItem, SzSource, SzWriteOptions, TarItem, TarItemKind, TarReader, TarWriter};

use crate::backend::{ArchiveBackend, CreateOptions, CreateResult, EditOptions, MissingItem, MissingReason, Progress, ProgressFn, PW_CHECK_BYTES};
use crate::error::ZipManiaError;
use crate::formats::CompressFormat;
use crate::inputs::InputItem;
use crate::outfile::{reserve_tmp, TmpPath, VolumeSet};

/// UI 레벨 → 7z 레벨(0/1/3/5/7/9)
fn normalize_level(level: u8) -> u32 {
    match level {
        0 => 0,
        1..=2 => 1,
        3..=4 => 3,
        5..=6 => 5,
        7..=8 => 7,
        _ => 9,
    }
}

fn unix(t: Option<SystemTime>) -> i64 {
    t.unwrap_or_else(SystemTime::now).duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn filetime(t: Option<SystemTime>) -> u64 {
    (unix(t).max(0) as u64 + 11_644_473_600) * 10_000_000
}

/// 산출 자리
enum Out {
    Single(TmpPath, File),
    Split(VolumeSet),
}

impl Out {
    fn new(target: &Path, volume: Option<u64>) -> Result<Out, ZipManiaError> {
        Ok(match volume {
            None => {
                let mut t = reserve_tmp(target)?;
                let f = t
                    .take_file()
                    .ok_or_else(|| ZipManiaError::new("output_error", "임시 파일 핸들을 얻지 못했습니다."))?;
                Out::Single(t, f)
            }
            Some(size) => Out::Split(VolumeSet::new(target, size)?),
        })
    }

    fn w(&mut self) -> &mut dyn WS {
        match self {
            Out::Single(_, f) => f,
            Out::Split(v) => v,
        }
    }

    /// 핸들 닫고 이동, 분할 = 볼륨 일괄
    fn commit(self) -> Result<(), ZipManiaError> {
        match self {
            Out::Single(t, f) => {
                drop(f);
                t.commit()
            }
            Out::Split(v) => v.commit().map(|_| ()),
        }
    }

    /// 분할 쓰기 오류 원문
    fn take_error(&mut self) -> Option<String> {
        match self {
            Out::Split(v) => v.take_error(),
            Out::Single(..) => None,
        }
    }
}

trait WS: Write + Seek + Send {}
impl<T: Write + Seek + Send> WS for T {}

/// 진행 콜백 포인터, SzSource 가 Send 를 요구 — 호출은 &mut 로 한 번에 하나, 앱 콜백은 작업 스레드 밖 호출 허용 (D3.32)
struct ProgressPtr(*mut (dyn FnMut(Progress) + 'static));

unsafe impl Send for ProgressPtr {}

impl ProgressPtr {
    fn new<'a>(f: &mut (dyn FnMut(Progress) + 'a)) -> Self {
        // 수명 지움, 이 값은 create/edit 호출 안에서만 삶
        ProgressPtr(unsafe { std::mem::transmute::<*mut (dyn FnMut(Progress) + 'a), *mut (dyn FnMut(Progress) + 'static)>(f) })
    }

    fn call(&mut self, p: Progress) {
        unsafe { (*self.0)(p) }
    }
}

/// 디스크 입력 → SzSource, 열지 못함 = 누락
struct Src<'a> {
    items: &'a [InputItem],
    skipped: Vec<MissingItem>,
    cancel: &'a AtomicBool,
    progress: ProgressPtr,
}

impl SzSource for Src<'_> {
    fn open(&mut self, i: usize) -> io::Result<Box<dyn Read + Send>> {
        let it = &self.items[i];
        let p = it.source.as_ref().ok_or_else(|| io::Error::other("no source"))?;
        Ok(Box::new(File::open(p)?))
    }

    fn skipped(&mut self, i: usize, err: io::Error) {
        self.skipped.push(MissingItem::detailed(&self.items[i].name, MissingReason::Read, err.to_string()));
    }

    fn progress(&mut self, done: u64, total: u64) -> bool {
        self.progress.call(Progress::new(done, total, None));
        !self.cancel.load(Ordering::Relaxed)
    }
}

fn new_items(items: &[InputItem]) -> Vec<SzNewItem> {
    items
        .iter()
        .map(|i| SzNewItem { name: i.name.clone(), is_dir: i.is_dir, size: i.size, mtime: Some(filetime(i.mtime)), attrib: i.attrib })
        .collect()
}

/// KPack 쓰기 오류 → ZipManiaError, 분할 원문 우선
fn write_err(e: KError, out: &mut Out) -> ZipManiaError {
    if let Some(msg) = out.take_error() {
        return ZipManiaError::new("output_error", format!("산출물을 쓰지 못했습니다: {msg}"));
    }
    match e {
        KError::Io(e) => ZipManiaError::new("output_error", format!("산출물을 쓰지 못했습니다: {e}")),
        e => ZipManiaError::new("engine_error", format!("압축에 실패했습니다: {e}")),
    }
}

/// 압축 생성, 7z 또는 tar
pub(super) fn create(opts: &CreateOptions, on_progress: &mut ProgressFn<'_>, cancel: &AtomicBool) -> CreateResult {
    if !matches!(opts.format, CompressFormat::SevenZip | CompressFormat::Tar) {
        return CreateResult::Failed(ZipManiaError::new("unsupported", "이 형식은 만들 수 없습니다."));
    }
    let (items, skipped) = crate::inputs::collect(&opts.inputs);
    if items.is_empty() {
        return CreateResult::Failed(ZipManiaError::new("no_input", "압축할 파일이 없습니다."));
    }
    let mut out = match Out::new(Path::new(&opts.output), opts.volume) {
        Ok(o) => o,
        Err(e) => return CreateResult::Failed(e),
    };
    let mut src = Src { items: &items, skipped, cancel, progress: ProgressPtr::new(on_progress) };
    let r = match opts.format {
        CompressFormat::Tar => write_tar(out.w(), &[], &items, &mut src),
        _ => {
            let pw = opts.password.as_deref().filter(|p| !p.is_empty());
            let wopt = SzWriteOptions {
                level: normalize_level(opts.level),
                threads: opts.threads.unwrap_or_else(|| SzWriteOptions::default().threads).max(1),
                solid: true,
                password: pw,
                encrypt_header: pw.is_some() && opts.encrypt_names,
                cancel: Some(cancel),
            };
            let mut w = out.w();
            kpack_format::create_7z(&mut w, &new_items(&items), &mut src, &wopt).map(drop)
        }
    };
    let Src { skipped, .. } = src;
    finish(r, out, skipped, cancel)
}

fn finish(r: Result<(), KError>, mut out: Out, skipped: Vec<MissingItem>, cancel: &AtomicBool) -> CreateResult {
    if cancel.load(Ordering::Relaxed) {
        return CreateResult::canceled();
    }
    if let Err(e) = r {
        return CreateResult::Failed(write_err(e, &mut out));
    }
    if let Err(e) = out.commit() {
        return CreateResult::Failed(e);
    }
    CreateResult::finish(skipped)
}

/// 읽는 도중에도 취소를 보는 입력, 큰 파일 하나를 담는 동안의 취소용
struct CancelRead<'a, R> {
    r: R,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.r.read(buf)
    }
}

/// tar 쓰기, keep = 옛 tar 에서 바이트 그대로 옮길 구간(원본, 범위들)
fn write_tar(w: &mut dyn WS, keep: &[(PathBuf, Vec<(u64, u64)>)], items: &[InputItem], src: &mut Src<'_>) -> Result<(), KError> {
    let mut bw = BufWriter::with_capacity(1 << 20, w);
    for (path, spans) in keep {
        let mut f = BufReader::new(File::open(path)?);
        for &(a, b) in spans {
            f.seek(SeekFrom::Start(a))?;
            let n = io::copy(&mut CancelRead { r: f.by_ref().take(b - a), cancel: src.cancel }, &mut bw)?;
            if n != b - a {
                return Err(KError::Truncated);
            }
        }
    }
    let total: u64 = items.iter().map(|i| i.size).sum();
    let mut done = 0u64;
    let mut tw = TarWriter::new(bw);
    for (i, it) in items.iter().enumerate() {
        if !src.progress(done, total) {
            return Err(KError::Cancelled);
        }
        let name = it.name.replace('\\', "/");
        let mtime = unix(it.mtime);
        if it.is_dir {
            tw.append(&TarItem { path: &name, kind: TarItemKind::Dir, size: 0, mtime, mode: 0o755 }, &mut io::empty())?;
            continue;
        }
        let mut f = match src.open(i) {
            Ok(r) => CancelRead { r, cancel: src.cancel },
            Err(e) => {
                src.skipped(i, e);
                continue;
            }
        };
        tw.append(&TarItem { path: &name, kind: TarItemKind::File, size: it.size, mtime, mode: 0o644 }, &mut f)?;
        done += it.size;
    }
    src.progress(total, total);
    tw.finish()?.flush()?;
    Ok(())
}

/// 지울 항목인가, 폴더 = 하위 포함, 새 항목과 같은 이름 = 교체
fn removed(path: &str, removes: &[String], new_names: &std::collections::HashSet<String>) -> bool {
    removes.iter().any(|r| path == r || path.starts_with(&format!("{r}/"))) || new_names.contains(path)
}

/// 앞부분만 받는 쓰기, 상한에 닿으면 오류로 해제를 멈추고 표시
struct Head {
    left: u64,
    full: Arc<AtomicBool>,
}

impl Write for Head {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.left = self.left.saturating_sub(b.len() as u64);
        if self.left == 0 {
            self.full.store(true, Ordering::Relaxed);
            return Err(io::Error::other("확인 끝"));
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 암호 걸린 7z 에 더하기 전 암호 확인, 폴더(압축 묶음)마다 첫 항목 중 가장 작은 것을 풀어 본다 (D3.42)
fn check_password(archive: &str, sz: &SevenZ, password: Option<&str>) -> Result<(), ZipManiaError> {
    let mut seen = std::collections::HashSet::new();
    let first = sz
        .entries()
        .iter()
        .filter(|e| e.encrypted && e.size > 0 && seen.insert(e.folder))
        .min_by_key(|e| e.size);
    let Some(e) = first else { return Ok(()) };
    if password.is_none() {
        return Err(super::arch::open_err(KError::NeedPassword, None));
    }
    let full = Arc::new(AtomicBool::new(false));
    let head = Head { left: PW_CHECK_BYTES, full: full.clone() };
    match super::Kpack::new().extract_entry_to_writer(archive, &e.name.replace('\\', "/"), Box::new(head), password) {
        Err(_) if !full.load(Ordering::Relaxed) => Err(super::arch::open_err(KError::WrongPassword, password)),
        _ => Ok(()),
    }
}

/// 편집, 7z = 옛 블록 복사 + 새 항목, tar = 옛 구간 바이트 복사 + 새 항목
pub(super) fn edit(opts: &EditOptions, on_progress: &mut ProgressFn<'_>, cancel: &AtomicBool) -> CreateResult {
    let ext = crate::formats::ext_of(&opts.archive);
    if !matches!(ext.as_str(), "7z" | "tar") {
        return CreateResult::Failed(ZipManiaError::new("unsupported", "이 형식은 편집을 지원하지 않습니다."));
    }
    if opts.add.is_empty() && opts.remove.is_empty() {
        return CreateResult::Failed(ZipManiaError::new("no_input", "편집할 내용이 없습니다."));
    }
    if crate::volumes::split_base(Path::new(&opts.archive)).is_some() {
        return CreateResult::Failed(ZipManiaError::new("unsupported", "분할 아카이브는 편집할 수 없습니다."));
    }
    let io_err = |e: io::Error| ZipManiaError::new("io_error", format!("아카이브를 읽지 못했습니다: {e}"));
    let removes: Vec<String> = opts.remove.iter().map(|s| s.replace('\\', "/").trim_end_matches('/').to_string()).collect();
    let (items, skipped) = crate::inputs::collect(&opts.add);
    if items.is_empty() && opts.remove.is_empty() {
        return CreateResult::Failed(ZipManiaError::new("no_input", "추가할 파일이 없습니다."));
    }
    let new_names: std::collections::HashSet<String> = items.iter().map(|i| i.name.replace('\\', "/")).collect();
    let password = opts.password.as_deref().filter(|p| !p.is_empty());
    let mut old = match File::open(&opts.archive) {
        Ok(f) => BufReader::new(f),
        Err(e) => return CreateResult::Failed(io_err(e)),
    };
    let mut out = match Out::new(Path::new(&opts.archive), None) {
        Ok(o) => o,
        Err(e) => return CreateResult::Failed(e),
    };
    let mut src = Src { items: &items, skipped, cancel, progress: ProgressPtr::new(on_progress) };
    let r = if ext == "7z" {
        let sz = match SevenZ::open(&mut old, password, kpack_format::Limits::default()) {
            Ok(s) => s,
            Err(e) => return CreateResult::Failed(super::arch::open_err(e, password)),
        };
        if !items.is_empty() {
            if let Err(e) = check_password(&opts.archive, &sz, password) {
                return CreateResult::Failed(e);
            }
        }
        let remove: Vec<bool> = sz.entries().iter().map(|e| removed(e.name.replace('\\', "/").trim_end_matches('/'), &removes, &new_names)).collect();
        let wopt = SzWriteOptions { level: 5, solid: true, password, encrypt_header: sz.header_encrypted() && password.is_some(), cancel: Some(cancel), ..SzWriteOptions::default() };
        let ed = SzEdit { old: &sz, remove: &remove, password };
        let mut w = out.w();
        kpack_format::edit_7z(&mut old, &ed, &mut w, &new_items(&items), &mut src, &wopt).map(drop)
    } else {
        match tar_spans(&mut old, &opts.archive, &removes, &new_names) {
            Ok(spans) => write_tar(out.w(), &[(PathBuf::from(&opts.archive), spans)], &items, &mut src),
            Err(KError::Io(e)) => return CreateResult::Failed(io_err(e)),
            Err(e) => return CreateResult::Failed(ZipManiaError::new("corrupt", format!("아카이브가 손상되었습니다: {e}"))),
        }
    };
    drop(old);
    let Src { skipped, .. } = src;
    match r {
        Err(e @ (KError::NeedPassword | KError::WrongPassword)) => CreateResult::Failed(super::arch::open_err(e, password)),
        r => finish(r, out, skipped, cancel),
    }
}

/// 남길 tar 항목의 바이트 구간, 항목 = start ~ 다음 항목 start(끝 = 끝 표시)
fn tar_spans(old: &mut BufReader<File>, archive: &str, removes: &[String], new_names: &std::collections::HashSet<String>) -> Result<Vec<(u64, u64)>, KError> {
    old.seek(SeekFrom::Start(0))?;
    let mut rd = TarReader::new(old);
    let mut ents = Vec::new();
    while let Some(e) = rd.next_entry()? {
        ents.push(e);
    }
    let end = rd.end_offset().ok_or(KError::Truncated)?;
    let (names, _) = super::arch::tar_names(&ents, archive);
    let mut spans: Vec<(u64, u64)> = Vec::new();
    for (k, e) in ents.iter().enumerate() {
        if removed(&names[k], removes, new_names) {
            continue;
        }
        let b = ents.get(k + 1).map_or(end, |n| n.start);
        match spans.last_mut() {
            Some(last) if last.1 == e.start => last.1 = b,
            _ => spans.push((e.start, b)),
        }
    }
    Ok(spans)
}
