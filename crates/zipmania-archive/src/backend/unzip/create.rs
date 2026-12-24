//! ZIP 생성, 편집, 산출물 = 임시 파일 생성 → rename(백엔드 공용 crate::outfile)
//! 암호 = ZipCrypto(기본) 또는 AES-256(zip_aes), 이름 = UTF-8(플래그 비트 11), 근거 (D3.13)

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::SystemTime;

use zip::unstable::write::FileOptionsExt;
use zip::write::{FileOptions, SimpleFileOptions};
use zip::{AesMode, CompressionMethod, ZipWriter};

use crate::backend::{CreateOptions, CreateResult, EditOptions, Progress, ProgressFn, PW_CHECK_BYTES};
use crate::error::ZipManiaError;
use crate::outfile::{reserve_tmp, OutSink, TmpPath, VolumeSet};

use super::{bigfile, canceled, entry_name, parallel, Archive};

/// 로컬 시간대 오프셋(1회 조회), zip 시각 = 로컬 시간 → UTC 로 적으면 날짜가 시간대만큼 어긋남
/// 조회 불가 환경(멀티스레드 Unix) = UTC
fn local_offset() -> time::UtcOffset {
    static OFF: OnceLock<time::UtcOffset> = OnceLock::new();
    *OFF.get_or_init(|| time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC))
}

/// SystemTime → zip MS-DOS 시각, 표현 불가 시 None
pub(super) fn dos_datetime(t: SystemTime) -> Option<zip::DateTime> {
    let odt = time::OffsetDateTime::from(t).to_offset(local_offset());
    zip::DateTime::from_date_and_time(
        u16::try_from(odt.year()).ok()?,
        odt.month() as u8,
        odt.day(),
        odt.hour(),
        odt.minute(),
        odt.second(),
    )
    .ok()
}

/// UI 레벨 → 압축 방식 + deflate 레벨, 0 = Store
/// deflate 레벨 0 도 무압축이지만 방식이 Deflate 로 남아 받는 쪽이 해제 코드를 탐(7-Zip -mx0 과 동일)
fn method_and_level(level: u8) -> (CompressionMethod, Option<i64>) {
    if level == 0 {
        (CompressionMethod::Stored, None)
    } else {
        (CompressionMethod::Deflated, Some(level.min(9) as i64))
    }
}

/// 4GiB 이상만 ZIP64. 상시 활성화 금지 — 크레이트가 모든 로컬 헤더 크기를 0xFFFFFFFF 로 적어
/// 7-Zip 이 열지 못함(실측), (D3.13)
const ZIP64_THRESHOLD: u64 = u32::MAX as u64;

/// 암호 제외 쓰기 옵션, 병렬 워커용 → 실패하지 않는 형태
pub(super) fn plain_options(level: u8, mtime: Option<SystemTime>, size: u64) -> SimpleFileOptions {
    let (method, lv) = method_and_level(level);
    let mut opt: SimpleFileOptions = FileOptions::default()
        .compression_method(method)
        .compression_level(lv)
        .large_file(size >= ZIP64_THRESHOLD);
    if let Some(t) = mtime.and_then(dos_datetime) {
        opt = opt.last_modified_time(t);
    }
    opt
}

/// 항목 1개의 쓰기 옵션 생성, aes = AES-256, 아니면 ZipCrypto
fn file_options(
    level: u8,
    password: Option<&str>,
    aes: bool,
    mtime: Option<SystemTime>,
    size: u64,
) -> Result<FileOptions<'_, ()>, ZipManiaError> {
    let mut opt: FileOptions<'_, ()> = plain_options(level, mtime, size);
    // 빈 비밀번호 = 암호 없음, 크레이트는 빈 값 거부 → 새 오류 코드 만들면 프런트에 미번역 코드 증가
    if let Some(pw) = password.filter(|p| !p.is_empty()) {
        opt = if aes {
            opt.with_aes_encryption(AesMode::Aes256, pw)
        } else {
            opt.with_deprecated_encryption(pw.as_bytes()).map_err(|e| super::map_err(e, true))?
        };
    }
    Ok(opt)
}

/// 취소, 오류 중단 시 임시 파일 미잔류
fn abort(tmp: &std::path::Path) {
    let _ = std::fs::remove_file(tmp);
}

/// 생성 경로용, 분할(None)은 writer 안의 VolumeSet Drop 이 정리
fn abort_out(tmp: Option<&TmpPath>) {
    if let Some(t) = tmp {
        abort(t);
    }
}

/// 호출마다 재할당 금지, 파일당 256KiB → 3000개에서 체감 비용(실측)
const READ_BUF: usize = 256 * 1024;

/// 파일 1개 → writer 스트리밍, 취소는 청크마다 확인, 인자 = 전부 호출측 재사용 상태
#[allow(clippy::too_many_arguments)]
fn stream_file<W: Write + std::io::Seek>(
    zw: &mut ZipWriter<W>,
    source: &std::path::Path,
    on_progress: &mut ProgressFn<'_>,
    name: &str,
    done: &mut u64,
    total: u64,
    cancel: &Arc<AtomicBool>,
    buf: &mut [u8],
) -> Result<bool, ZipManiaError> {
    let mut f = File::open(source)
        .map_err(|e| ZipManiaError::new("io_error", format!("원본을 열지 못했습니다: {e}")))?;
    let mut reported = false;
    loop {
        if canceled(cancel) {
            return Ok(false);
        }
        let n = f
            .read(buf)
            .map_err(|e| ZipManiaError::new("io_error", format!("원본을 읽지 못했습니다: {e}")))?;
        if n == 0 {
            break;
        }
        zw.write_all(&buf[..n])
            .map_err(|e| ZipManiaError::new("output_error", format!("압축 쓰기 실패: {e}")))?;
        *done += n as u64;
        // 이름은 1회만 전송, 청크마다 String 생성 시 수천 번 할당
        if reported {
            on_progress(Progress::new(*done, total, None));
        } else {
            on_progress(Progress::new(*done, total, Some(name.to_string())));
            reported = true;
        }
    }
    Ok(true)
}

/// 압축 생성
pub fn do_create(
    opts: &CreateOptions,
    on_progress: &mut ProgressFn<'_>,
    cancel: Arc<AtomicBool>,
) -> CreateResult {
    if opts.inputs.is_empty() {
        return CreateResult::Failed(ZipManiaError::new("no_input", "압축할 파일이 없습니다."));
    }
    let (items, skipped) = crate::inputs::collect(&opts.inputs);
    if items.is_empty() {
        return CreateResult::Failed(ZipManiaError::new("no_input", "압축할 파일이 없습니다."));
    }

    let out_path = PathBuf::from(&opts.output);
    // 자리를 create_new 로 선점, 이름만 만들고 File::create 하면 그 사이에 놓인 것을 truncate
    // 선점한 빈 파일이므로 아래에서 truncate 안 함, 분할은 VolumeSet 이 볼륨마다 선점
    // 경로 재개방 금지 — 그 사이 경로 삭제나 링크 전환 시 엉뚱한 대상 포착
    let (tmp_path, sink) = match opts.volume {
        None => {
            let mut t = match reserve_tmp(&out_path) {
                Ok(p) => p,
                Err(e) => return CreateResult::Failed(e),
            };
            let Some(file) = t.take_file() else {
                return CreateResult::Failed(ZipManiaError::new(
                    "output_error",
                    "임시 파일 핸들을 얻지 못했습니다.",
                ));
            };
            (Some(t), OutSink::File(file))
        }
        Some(size) => match VolumeSet::new(&out_path, size) {
            Ok(v) => (None, OutSink::Volumes(v)),
            Err(e) => return CreateResult::Failed(e),
        },
    };
    let total: u64 = items.iter().map(|i| i.size).sum();

    let mut zw = ZipWriter::new(BufWriter::with_capacity(READ_BUF, sink));
    let mut done = 0u64;
    let mut buf = vec![0u8; READ_BUF];

    // 병렬 압축, deflate 는 단일 스트림 병렬화 불가 → 파일 단위 분산(7-Zip 과 동일)
    // 암호 시 사용 금지 — raw_copy_file 이 암호 정보를 못 옮겨 암호화 바이트가 평문으로 표시됨
    let pw = opts.password.as_deref().filter(|p| !p.is_empty());
    let workers = parallel::worker_count();
    let lv = opts.level;
    // 청크 병렬 후보가 바이트의 절반을 넘으면 파일 단위 파이프라인을 열지 않는다
    // 둘을 함께 돌리면 스레드가 초과 구독되고, 큰 파일이 순차로 밀리면 그쪽이 전체를 지배
    let chunk_bytes: u64 = items
        .iter()
        .filter(|i| bigfile::eligible(i, lv, workers))
        .map(|i| i.size)
        .sum();
    let elig: Vec<usize> = if pw.is_some() || chunk_bytes * 2 > total {
        Vec::new()
    } else {
        parallel::eligible(&items, workers)
    };
    let elig_set: HashSet<usize> = elig.iter().copied().collect();
    let mut pipe = if elig.is_empty() {
        None
    } else {
        Some(parallel::Pipeline::start(
            &items,
            &elig,
            workers,
            |it| plain_options(lv, it.mtime, it.size),
            cancel.clone(),
        ))
    };

    /// 중단 시 워커 정지 필수, 미정지 → 예산 대기로 멈춤
    macro_rules! bail {
        ($zw:expr, $pipe:expr, $ret:expr) => {{
            let _ = $zw.finish();
            if let Some(p) = $pipe.take() {
                p.stop();
            }
            abort_out(tmp_path.as_ref());
            return $ret;
        }};
    }
    let canceled_result = CreateResult::canceled;

    for (idx, item) in items.iter().enumerate() {
        if canceled(&cancel) {
            bail!(zw, pipe, canceled_result());
        }
        let name = item.name.replace('\\', "/");

        if item.is_dir {
            let opt = plain_options(opts.level, item.mtime, 0);
            if let Err(e) = zw.add_directory(&name, opt) {
                bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false)));
            }
            continue;
        }
        let Some(source) = item.source.as_deref() else {
            continue;
        };

        // 병렬 항목 = 이미 압축됨 → 재압축 없이 이동
        // TooBig 는 실패 아님, 수집 후 파일이 커진 것 → 순차 스트리밍으로 처리하면 결과 동일
        let mut ready: Option<Vec<u8>> = None;
        let mut regrew = false;
        if elig_set.contains(&idx) {
            let Some(p) = pipe.as_ref() else {
                unreachable!("병렬 목록이 있는데 파이프라인이 없다")
            };
            match p.take(idx, &cancel) {
                None => bail!(zw, pipe, canceled_result()),
                Some(Err(e)) => bail!(zw, pipe, CreateResult::Failed(e)),
                Some(Ok(parallel::Piece::Zip(b))) => ready = Some(b),
                Some(Ok(parallel::Piece::TooBig)) => regrew = true,
            }
        }
        if let Some(bytes) = ready {
            let mut one = match zip::ZipArchive::new(Cursor::new(bytes)) {
                Ok(a) => a,
                Err(e) => bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false))),
            };
            let entry = match one.by_index_raw(0) {
                Ok(e) => e,
                Err(e) => bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false))),
            };
            if let Err(e) = zw.raw_copy_file_rename(entry, &name) {
                bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false)));
            }
            done += item.size;
            on_progress(Progress::new(done, total, Some(name)));
            continue;
        }

        // 큰 단일 파일 = 청크 병렬 deflate, 파이프라인 워커가 남아 있으면 초과 구독이라 양보
        if pw.is_none()
            && !regrew
            && bigfile::eligible(item, opts.level, workers)
            && pipe.as_ref().is_none_or(|p| p.drained())
        {
            let done_before = done;
            let big = bigfile::compress(
                source,
                item.size,
                item.mtime,
                opts.level,
                &out_path,
                workers,
                on_progress,
                &name,
                &mut done,
                total,
                &cancel,
            );
            match big {
                Err(e) => bail!(zw, pipe, CreateResult::Failed(e)),
                Ok(bigfile::Outcome::Canceled) => bail!(zw, pipe, canceled_result()),
                // 크기 불일치 = 실패 아님, 진행량을 되돌리고 순차 경로가 다시 읽는다
                Ok(bigfile::Outcome::TooBig) => {
                    done = done_before;
                    regrew = true;
                }
                Ok(bigfile::Outcome::Zip { tmp, file }) => {
                    let mut one = match zip::ZipArchive::new(file) {
                        Ok(a) => a,
                        Err(e) => bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false))),
                    };
                    let copied = match one.by_index_raw(0) {
                        Ok(entry) => zw.raw_copy_file_rename(entry, &name),
                        Err(e) => bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false))),
                    };
                    // 임시 파일 삭제는 핸들을 닫은 뒤(Drop 순서 고정)
                    drop(one);
                    drop(tmp);
                    if let Err(e) = copied {
                        bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false)));
                    }
                    continue;
                }
            }
        }

        // 나머지(폴더, 큰 파일, 암호) = 스트리밍 압축, 증가 확인 항목만 크기를 다시
        // 읽는다 — ZIP64 판정이 이 값으로 선다(전부 stat 하지는 않는다, D3.13)
        let size_for_opt = if regrew {
            std::fs::metadata(source)
                .map(|m| m.len())
                .unwrap_or(item.size)
                .max(item.size)
        } else {
            item.size
        };
        let opt = match file_options(opts.level, pw, opts.zip_aes, item.mtime, size_for_opt) {
            Ok(o) => o,
            Err(e) => bail!(zw, pipe, CreateResult::Failed(e)),
        };
        if let Err(e) = zw.start_file(&name, opt) {
            bail!(zw, pipe, CreateResult::Failed(super::map_err(e, false)));
        }
        match stream_file(
            &mut zw,
            source,
            on_progress,
            &name,
            &mut done,
            total,
            &cancel,
            &mut buf,
        ) {
            Ok(true) => {}
            Ok(false) => bail!(zw, pipe, canceled_result()),
            Err(e) => bail!(zw, pipe, CreateResult::Failed(e)),
        }
    }

    if let Some(p) = pipe.take() {
        p.stop();
    }

    let sink = match zw.finish() {
        Ok(mut w) => {
            if let Err(e) = w.flush() {
                abort_out(tmp_path.as_ref());
                return CreateResult::Failed(ZipManiaError::new(
                    "output_error",
                    format!("압축을 마무리하지 못했습니다: {e}"),
                ));
            }
            match w.into_inner() {
                Ok(s) => s,
                Err(e) => {
                    abort_out(tmp_path.as_ref());
                    return CreateResult::Failed(ZipManiaError::new(
                        "output_error",
                        format!("압축을 마무리하지 못했습니다: {e}"),
                    ));
                }
            }
        }
        Err(e) => {
            abort_out(tmp_path.as_ref());
            return CreateResult::Failed(super::map_err(e, false));
        }
    };

    // TmpPath::commit 사용, commit_replace 직접 호출 시 committed 미설정 → Drop 이 재삭제 시도
    // Windows = 열린 핸들 rename 불가, 단일 파일은 핸들 먼저 드롭
    let committed = match (tmp_path, sink) {
        (Some(t), OutSink::File(f)) => {
            drop(f);
            t.commit()
        }
        (None, OutSink::Volumes(v)) => v.commit().map(|_| ()),
        _ => Err(ZipManiaError::new("output_error", "산출 자리가 어긋났습니다.")),
    };
    if let Err(e) = committed {
        return CreateResult::Failed(e);
    }
    on_progress(Progress::finished(total));
    CreateResult::finish(skipped)
}

/// 일반 플래그의 암호, 데이터 설명자 비트
const FLAG_ENCRYPTED: u8 = 1;
const FLAG_DESCRIPTOR: u8 = 1 << 3;

const LOCAL_SIG: &[u8; 4] = b"PK\x03\x04";
const CENTRAL_SIG: &[u8; 4] = b"PK\x01\x02";

/// 헤더의 플래그(2), 방식(2), 시각(2), 날짜(2), at = 헤더 시작, off = 로컬 6 / 중앙 8
fn read_meta(f: &mut File, at: u64, sig: &[u8; 4], off: u64) -> std::io::Result<[u8; 8]> {
    let mut head = [0u8; 4];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut head)?;
    if &head != sig {
        return Err(std::io::Error::other("ZIP 헤더 자리가 어긋났습니다"));
    }
    let mut b = [0u8; 8];
    f.seek(SeekFrom::Start(at + off))?;
    f.read_exact(&mut b)?;
    Ok(b)
}

/// 데이터 설명자, zip64 = 크기 8바이트씩
fn descriptor(crc: u32, packed: u64, size: u64, zip64: bool) -> Vec<u8> {
    let mut v = b"PK\x07\x08".to_vec();
    v.extend(crc.to_le_bytes());
    for n in [packed, size] {
        if zip64 {
            v.extend(n.to_le_bytes());
        } else {
            v.extend((n as u32).to_le_bytes());
        }
    }
    v
}

/// 옮긴 ZipCrypto 항목의 암호, 설명자 비트와 시각을 원본대로, items = (산출물 인덱스, 원본 중앙 헤더 값)
/// 크레이트의 raw 복사는 AES 만 유지, 설명자가 있으면 암호 확인값 = 시각 (D3.42)
fn restore_crypto(file: &mut File, items: &[(usize, [u8; 8])]) -> Result<(), ZipManiaError> {
    let mut at = Vec::new();
    {
        let mut ar = zip::ZipArchive::new(BufReader::new(&*file)).map_err(|e| super::map_err(e, false))?;
        for (i, src) in items {
            let f = ar.by_index_raw(*i).map_err(|e| super::map_err(e, false))?;
            at.push((f.header_start(), LOCAL_SIG, 6, src));
            at.push((f.central_header_start(), CENTRAL_SIG, 8, src));
        }
    }
    for (start, sig, off, src) in at {
        read_meta(file, start, sig, off)
            .and_then(|mut b| {
                b[0] |= src[0] & (FLAG_ENCRYPTED | FLAG_DESCRIPTOR);
                b[4..].copy_from_slice(&src[4..]);
                file.seek(SeekFrom::Start(start + off))?;
                file.write_all(&b)
            })
            .map_err(|e| ZipManiaError::new("output_error", format!("암호 표시를 쓰지 못했습니다: {e}")))?;
    }
    Ok(())
}

/// 암호 걸린 zip 에 더하기 전 암호 확인, 비지 않은 가장 작은 암호 항목을 풀어 본다, 암호 항목 없음 = 통과
/// 확인 없이 더하면 추가분만 평문이거나 다른 암호 (D3.42)
fn check_password(ar: &mut Archive, password: Option<&str>) -> Result<(), ZipManiaError> {
    let mut pick: Option<(bool, u64, usize)> = None;
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(|e| super::map_err(e, false))?;
        let key = (f.size() == 0, f.size(), i);
        if f.encrypted() && !f.is_dir() && pick.is_none_or(|p| key < p) {
            pick = Some(key);
        }
    }
    let Some((_, _, i)) = pick else { return Ok(()) };
    let f = super::open_entry(ar, i, password)?;
    // ZipCrypto 확인값은 1바이트라 우연 통과가 있다, 내용과 CRC 까지
    std::io::copy(&mut f.take(PW_CHECK_BYTES), &mut std::io::sink())
        .map(drop)
        .map_err(|_| ZipManiaError::new("wrong_password", "비밀번호가 올바르지 않습니다."))
}

/// 아카이브 편집, 기존 항목 = 재압축 없이 복사, 추가분만 새로 압축
pub fn do_edit(
    mut ar: Archive,
    opts: &EditOptions,
    on_progress: &mut ProgressFn<'_>,
    cancel: Arc<AtomicBool>,
) -> CreateResult {
    if !opts.add.is_empty() {
        if let Err(e) = check_password(&mut ar, opts.password.as_deref().filter(|p| !p.is_empty())) {
            return CreateResult::Failed(e);
        }
    }
    let arc_path = PathBuf::from(&opts.archive);
    let mut tmp_path = match reserve_tmp(&arc_path) {
        Ok(p) => p,
        Err(e) => return CreateResult::Failed(e),
    };

    // 삭제 대상 = 지정 경로 자신 + 하위 전체
    let removes: Vec<String> = opts.remove.iter().map(|s| s.replace('\\', "/")).collect();
    let is_removed = |name: &str| {
        removes
            .iter()
            .any(|r| name == r || name.starts_with(&format!("{r}/")))
    };

    let (new_items, skipped) = crate::inputs::collect(&opts.add);
    let total: u64 = new_items.iter().map(|i| i.size).sum();

    // 경로 재개방 금지 — 그 사이 경로 삭제나 링크 전환 시 엉뚱한 대상 포착
    let Some(file) = tmp_path.take_file() else {
        return CreateResult::Failed(ZipManiaError::new(
            "output_error",
            "임시 파일 핸들을 얻지 못했습니다.",
        ));
    };
    // 같은 파일 위치를 나눠 쓰는 핸들, 항목 뒤 데이터 설명자용
    let mut tail = match file.try_clone() {
        Ok(f) => f,
        Err(e) => return CreateResult::Failed(ZipManiaError::new("output_error", format!("임시 파일 핸들을 얻지 못했습니다: {e}"))),
    };
    let mut zw = ZipWriter::new(BufWriter::with_capacity(READ_BUF, file));
    let mut buf = vec![0u8; READ_BUF];

    // 새 이름이 기존 것을 밀어냄(같은 이름 중복 방지)
    let incoming: Vec<String> = new_items.iter().map(|i| i.name.replace('\\', "/")).collect();

    let enc = ar.enc;
    // 기존 암호 방식, 추가분도 같은 방식으로
    let mut aes = false;
    // 옮긴 항목 수, 그중 ZipCrypto 항목(산출물 인덱스, 원본 중앙 헤더 값)
    let mut copied = 0usize;
    let mut crypto: Vec<(usize, [u8; 8])> = Vec::new();
    for i in 0..ar.len() {
        if canceled(&cancel) {
            let _ = zw.finish();
            abort(&tmp_path);
            return CreateResult::canceled();
        }
        let f = match ar.by_index_raw(i) {
            Ok(f) => f,
            Err(e) => {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::Failed(super::map_err(e, false));
            }
        };
        // options 는 읽은 항목의 암호를 AES 일 때만 담음(ZipCrypto = 거짓)
        let is_aes = f.options().has_encryption();
        aes |= is_aes;
        let name = entry_name(&f, enc);
        if is_removed(&name) || incoming.contains(&name) {
            continue;
        }
        let mut after = None;
        if f.encrypted() && !is_aes {
            let meta = File::open(&arc_path)
                .and_then(|mut src| read_meta(&mut src, f.central_header_start(), CENTRAL_SIG, 8));
            let meta = match meta {
                Ok(m) => m,
                Err(e) => {
                    let _ = zw.finish();
                    abort(&tmp_path);
                    return CreateResult::Failed(ZipManiaError::new("io_error", format!("원본을 읽지 못했습니다: {e}")));
                }
            };
            if meta[0] & FLAG_DESCRIPTOR != 0 {
                let zip64 = f.size().max(f.compressed_size()) > ZIP64_THRESHOLD;
                after = Some(descriptor(f.crc32(), f.compressed_size(), f.size(), zip64));
            }
            crypto.push((copied, meta));
        }
        // 옛 이름 = 푼 이름을 UTF-8 로, name() 그대로면 CP437 해석이 굳음
        let raw_name = match (super::is_legacy_name(&f), f.is_dir()) {
            (false, _) => f.name().to_string(),
            (true, true) => format!("{name}/"),
            (true, false) => name,
        };
        if let Err(e) = zw.raw_copy_file_rename(f, raw_name) {
            let _ = zw.finish();
            abort(&tmp_path);
            return CreateResult::Failed(super::map_err(e, false));
        }
        copied += 1;
        if let Some(d) = after {
            if let Err(e) = zw.flush().and_then(|()| tail.write_all(&d)) {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::Failed(ZipManiaError::new("output_error", format!("압축 쓰기 실패: {e}")));
            }
        }
    }

    let mut done = 0u64;
    for item in &new_items {
        if canceled(&cancel) {
            let _ = zw.finish();
            abort(&tmp_path);
            return CreateResult::canceled();
        }
        let name = item.name.replace('\\', "/");
        // 암호 = 아카이브에 걸린 것 그대로, 평문 삽입 시 한 아카이브에 암호, 평문 혼재
        let opt = match file_options(5, opts.password.as_deref(), aes, item.mtime, item.size) {
            Ok(o) => o,
            Err(e) => {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::Failed(e);
            }
        };
        if item.is_dir {
            if let Err(e) = zw.add_directory(&name, opt) {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::Failed(super::map_err(e, false));
            }
            continue;
        }
        if let Err(e) = zw.start_file(&name, opt) {
            let _ = zw.finish();
            abort(&tmp_path);
            return CreateResult::Failed(super::map_err(e, false));
        }
        let Some(source) = item.source.as_deref() else {
            continue;
        };
        match stream_file(&mut zw, source, on_progress, &name, &mut done, total, &cancel, &mut buf) {
            Ok(true) => {}
            Ok(false) => {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::canceled();
            }
            Err(e) => {
                let _ = zw.finish();
                abort(&tmp_path);
                return CreateResult::Failed(e);
            }
        }
    }

    match zw.finish() {
        Ok(mut w) => {
            if let Err(e) = w.flush() {
                abort(&tmp_path);
                return CreateResult::Failed(ZipManiaError::new(
                    "output_error",
                    format!("압축을 마무리하지 못했습니다: {e}"),
                ));
            }
            if !crypto.is_empty() {
                if let Err(e) = restore_crypto(w.get_mut(), &crypto) {
                    abort(&tmp_path);
                    return CreateResult::Failed(e);
                }
            }
        }
        Err(e) => {
            abort(&tmp_path);
            return CreateResult::Failed(super::map_err(e, false));
        }
    }

    // Windows 덮어쓰기 조건: 원본 핸들 해제
    drop(ar);
    drop(tail);
    if let Err(e) = tmp_path.commit() {
        return CreateResult::Failed(e);
    }
    on_progress(Progress::finished(total));
    CreateResult::finish(skipped)
}


