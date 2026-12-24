//! 창이 부르는 압축모듈 작업, 워커 스레드에서 돌고 결과는 jobs::post 로 그 창 앞에
//! 세션 암호 = 아카이브 하나의 마지막 성공 암호(모든 창 공유, 재입력 방지)

use std::collections::HashMap;
use std::sync::Mutex;

use zipmania_archive::{
    CompressFormat, CreateOptions, CreateResult, EditOptions, ExtractOptions, ExtractResult, OverwriteMode, Router,
    ZipManiaError,
};

use crate::jobs::{self, Fault, JobEvent, JobGuard, JobInfo, JOBS};
use crate::models::{JobDone, JobErrorEvent};

/// 검사 대상 최대 크기(10MB), 그 이상은 skipped
const MAX_SCAN_SIZE: u64 = 10 * 1024 * 1024;
/// 미리보기 상한, 실제 풀린 바이트 기준(신고 크기 아님)
pub const PREVIEW_MAX_BYTES: u64 = 32 * 1024 * 1024;

fn fault(e: ZipManiaError) -> Fault {
    (e.code, e.message)
}

static SESSION_PW: Mutex<Option<(String, String)>> = Mutex::new(None);

/// 세션 암호 조회(같은 아카이브일 때만)
pub fn session_pw_get(archive: &str) -> Option<String> {
    let guard = SESSION_PW.lock().ok()?;
    match &*guard {
        Some((a, p)) if a == archive => Some(p.clone()),
        _ => None,
    }
}

/// 세션 암호 저장(빈 문자열 무시)
pub fn session_pw_set(archive: &str, pw: &str) {
    if pw.is_empty() {
        return;
    }
    if let Ok(mut g) = SESSION_PW.lock() {
        *g = Some((archive.to_string(), pw.to_string()));
    }
}

/// 다른 아카이브의 세션 암호 폐기
pub fn session_pw_clear_if_other(archive: &str) {
    if let Ok(mut g) = SESSION_PW.lock() {
        if matches!(&*g, Some((a, _)) if a != archive) {
            *g = None;
        }
    }
}

pub fn router() -> Router {
    Router::new()
}

/// 해제 전 충돌 검사 → 대상 폴더에 이미 있는 내부 경로 목록
/// 암호는 extract 와 같이 세션 값으로 보충, 한쪽만 보충 시 묻기인데도 덮어쓰기(D3.5)
pub fn check_conflicts(
    archive: &str,
    dest: &str,
    keep_paths: bool,
    selected: &[String],
    password: Option<String>,
) -> Result<Vec<String>, ZipManiaError> {
    let router = router();
    let password = password.or_else(|| session_pw_get(archive));
    router
        .for_archive(archive)
        .find_conflicts(archive, dest, keep_paths, selected, password.as_deref())
}

/// 해제 작업 시작 → job_id, 결과는 hwnd 앞으로 JobEvent(Progress, Done, Error)
/// selected 빈 값 = 전체, overwrite = 확정 정책, decisions = 파일별 선택(정책보다 우선), 동시 1작업
pub fn extract(
    hwnd: isize,
    archive: String,
    dest: String,
    selected: Vec<String>,
    keep_paths: bool,
    overwrite: &str,
    decisions: HashMap<String, String>,
    password: Option<String>,
) -> Result<String, ZipManiaError> {
    let password = password.or_else(|| session_pw_get(&archive));
    let decisions = decisions
        .into_iter()
        .map(|(k, v)| (k.replace('\\', "/"), OverwriteMode::from_str(&v)))
        .collect();
    let opts = ExtractOptions {
        archive,
        dest,
        keep_paths,
        overwrite: OverwriteMode::from_str(overwrite),
        password,
        selected,
        decisions,
    };

    let job_id = JOBS.next_id();
    let cancel = JOBS.start(
        &job_id,
        JobInfo { kind: "extract", target: opts.dest.clone(), owner: hwnd.to_string() },
    )?;

    // 가드는 스레드 밖에서 생성, 안에서 만들면 spawn 실패 시 등록이 남아 영구 job_busy
    let job = JobGuard::new(job_id.clone());
    let id = job_id.clone();
    std::thread::spawn(move || {
        let job = job;
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        let result = router.for_archive(&opts.archive).extract(&opts, &mut on_progress, cancel);
        // 성공 시에만 세션 암호 보관
        if let (Some(pw), ExtractResult::Done { status, .. }) = (&opts.password, &result) {
            if *status == "ok" || *status == "warning" {
                session_pw_set(&opts.archive, pw);
            }
        }
        // 결과 통지 전에 작업 맵에서 제거
        job.release();
        jobs::post(hwnd, extract_event(&id, result));
    });
    Ok(job_id)
}

/// 탐색기 끌어 놓기 해제(selected 를 dest 아래 경로 유지, 이미 있는 파일 건너뜀) → (job_id, 취소 플래그)
/// 작업 등록 없음 = 다른 창 작업과 동시 가능, 모달 진행 창이 끝까지 기다린다(D3.15), 결과는 hwnd 앞으로 JobEvent
/// password None = 세션 암호, 준 암호는 성공 시 세션 암호로 보관
pub fn extract_for_drag(
    hwnd: isize,
    archive: String,
    dest: String,
    selected: Vec<String>,
    password: Option<String>,
) -> Result<(String, std::sync::Arc<std::sync::atomic::AtomicBool>), ZipManiaError> {
    let given = password.is_some();
    let password = password.or_else(|| session_pw_get(&archive));
    let opts = ExtractOptions {
        archive,
        dest,
        keep_paths: true,
        overwrite: OverwriteMode::Skip,
        password,
        selected,
        decisions: HashMap::new(),
    };
    let job_id = JOBS.next_id();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (id, flag) = (job_id.clone(), cancel.clone());
    let low = crate::priority::begin();
    std::thread::spawn(move || {
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        // 패닉도 결과로, 이벤트가 안 오면 진행 창의 중첩 루프가 끝나지 않는다
        let run = std::panic::AssertUnwindSafe(|| router.for_archive(&opts.archive).extract(&opts, &mut on_progress, flag));
        let ev = match std::panic::catch_unwind(run) {
            Ok(result) => {
                if let (true, Some(pw), ExtractResult::Done { status, .. }) = (given, &opts.password, &result) {
                    if *status == "ok" || *status == "warning" {
                        session_pw_set(&opts.archive, pw);
                    }
                }
                extract_event(&id, result)
            }
            Err(_) => JobEvent::Error(JobErrorEvent { job_id: id.clone(), code: "engine_error".into(), message: String::new() }),
        };
        drop(low);
        jobs::post(hwnd, ev);
    });
    Ok((job_id, cancel))
}

fn extract_event(job_id: &str, result: ExtractResult) -> JobEvent {
    match result {
        ExtractResult::Done { status, missing, missing_total } => JobEvent::Done(JobDone {
            job_id: job_id.to_string(),
            status: status.to_string(),
            missing,
            missing_total,
        }),
        ExtractResult::Failed(err) => JobEvent::Error(JobErrorEvent {
            job_id: job_id.to_string(),
            code: err.code,
            message: err.message,
        }),
    }
}

/// 압축 작업 시작 → job_id, 결과는 hwnd 앞으로 JobEvent, output = 확정 경로, 동시 1작업
pub fn create(
    hwnd: isize,
    output: String,
    inputs: Vec<String>,
    format: &str,
    level: u8,
    password: Option<String>,
    encrypt_names: bool,
    zip_aes: bool,
    volume: u64,
) -> Result<String, ZipManiaError> {
    let format_str = format.to_string();
    let opts = CreateOptions {
        output,
        inputs,
        format: CompressFormat::from_str(format),
        level,
        password: password.filter(|p| !p.is_empty()),
        encrypt_names,
        zip_aes,
        volume: if volume > 0 { Some(volume) } else { None },
        threads: None,
    };
    let job_id = JOBS.next_id();
    let cancel = JOBS.start(
        &job_id,
        JobInfo { kind: "compress", target: opts.output.clone(), owner: hwnd.to_string() },
    )?;
    // 가드는 스레드 밖에서 생성, 안에서 만들면 spawn 실패 시 등록이 남아 영구 job_busy
    let job = JobGuard::new(job_id.clone());
    let id = job_id.clone();
    std::thread::spawn(move || {
        let job = job;
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        let result = router.for_format(&format_str).create(&opts, &mut on_progress, cancel);
        // 결과 통지 전에 작업 맵에서 제거
        job.release();
        jobs::post(hwnd, create_event(&id, result));
    });
    Ok(job_id)
}

fn create_event(job_id: &str, result: CreateResult) -> JobEvent {
    match result {
        CreateResult::Done { status, missing, missing_total } => JobEvent::Done(JobDone {
            job_id: job_id.to_string(),
            status: status.to_string(),
            missing,
            missing_total,
        }),
        CreateResult::Failed(err) => JobEvent::Error(JobErrorEvent {
            job_id: job_id.to_string(),
            code: err.code,
            message: err.message,
        }),
    }
}

/// 압축 후 검사, 콘솔 -testdst 와 같은 backend.test, 작업 등록 없음(쓰기 없음), 결과는 JobEvent::Verified
/// 분할 세트 = name.7z 없음, name.7z.001 부터
pub fn verify_archive(hwnd: isize, archive: String, password: Option<String>) {
    let low = crate::priority::begin();
    std::thread::spawn(move || {
        let target = {
            let p = std::path::Path::new(&archive);
            if p.exists() {
                archive.clone()
            } else {
                zipmania_archive::volumes::volume_name(p, 1).to_string_lossy().to_string()
            }
        };
        let error = router()
            .for_archive(&target)
            .test(&target, password.as_deref())
            .err()
            .map(|e| (e.code, e.message));
        drop(low);
        jobs::post(hwnd, JobEvent::Verified { archive, error });
    });
}

/// 취소 요청, 없는 작업이면 false
pub fn cancel(job_id: &str) -> bool {
    JOBS.cancel(job_id)
}

/// 아카이브 목록(워커) → JobEvent::Listed, 다른 아카이브면 이전 세션 암호 폐기, 성공 시 세션 보관
pub fn list_archive(hwnd: isize, archive: String, password: Option<String>) {
    std::thread::spawn(move || {
        session_pw_clear_if_other(&archive);
        let password = password.or_else(|| session_pw_get(&archive));
        let result = router()
            .for_archive(&archive)
            .list(&archive, password.as_deref())
            .map_err(fault);
        if result.is_ok() {
            if let Some(pw) = &password {
                session_pw_set(&archive, pw);
            }
        }
        // 옛 인코딩 이름이 있으면 지금 인코딩 id, 상태 표시줄 선택용 (D3.25)
        let encoding = result
            .is_ok()
            .then(|| zipmania_archive::backend::name_encoding(&archive))
            .flatten()
            .map(|e| e.id().to_string());
        jobs::post(hwnd, JobEvent::Listed { archive, password, encoding, result });
    });
}

/// 아카이브 이름 인코딩 사용자 선택, 이 프로세스의 모든 창이 같은 값 사용 (D3.25)
pub fn set_name_encoding(archive: &str, id: &str) {
    zipmania_archive::names::set_override(archive, zipmania_archive::names::NameEnc::from_id(id));
}

/// 무결성 테스트 작업 → job_id, 결과는 JobEvent::TestReport(항목별 CRC) 또는 Error, 개별 CRC 오류 = ok=false
pub fn start_test(hwnd: isize, archive: String, password: Option<String>) -> Result<String, ZipManiaError> {
    let password = password.or_else(|| session_pw_get(&archive));
    let job_id = JOBS.next_id();
    let cancel = JOBS.start(&job_id, JobInfo { kind: "test", target: archive.clone(), owner: hwnd.to_string() })?;
    let job = JobGuard::new(job_id.clone());
    let id = job_id.clone();
    std::thread::spawn(move || {
        let job = job;
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        let result = router.for_archive(&archive).test_report(&archive, password.as_deref(), &mut on_progress, cancel);
        job.release();
        match result {
            Ok(entries) => {
                if let Some(pw) = &password {
                    session_pw_set(&archive, pw);
                }
                jobs::post(hwnd, JobEvent::TestReport { job_id: id, entries });
            }
            Err(err) => jobs::post(hwnd, JobEvent::Error(JobErrorEvent { job_id: id, code: err.code, message: err.message })),
        }
    });
    Ok(job_id)
}

/// AMSI 바이러스 검사 작업 → job_id, 결과는 JobEvent::ScanReport 또는 Error(amsi_unavailable 포함)
/// status = clean|malware|error|skipped, 10MB 미만만 메모리 해제
pub fn start_scan(hwnd: isize, archive: String, password: Option<String>) -> Result<String, ZipManiaError> {
    let password = password.or_else(|| session_pw_get(&archive));
    let job_id = JOBS.next_id();
    let cancel = JOBS.start(&job_id, JobInfo { kind: "scan", target: archive.clone(), owner: hwnd.to_string() })?;
    let job = JobGuard::new(job_id.clone());
    let id = job_id.clone();
    std::thread::spawn(move || {
        let job = job;
        let Some(session) = crate::amsi::AmsiSession::new("ZipMania") else {
            job.release();
            jobs::post(
                hwnd,
                JobEvent::Error(JobErrorEvent {
                    job_id: id,
                    code: "amsi_unavailable".to_string(),
                    message: "AMSI 바이러스 검사를 사용할 수 없습니다.".to_string(),
                }),
            );
            return;
        };
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        let scan: zipmania_archive::ScanFn = Box::new(move |name, data| session.scan(name, data));
        let result = router.for_archive(&archive).scan_report(
            &archive,
            password.as_deref(),
            MAX_SCAN_SIZE,
            scan,
            &mut on_progress,
            cancel,
        );
        job.release();
        match result {
            Ok(entries) => {
                if let Some(pw) = &password {
                    session_pw_set(&archive, pw);
                }
                jobs::post(hwnd, JobEvent::ScanReport { job_id: id, entries });
            }
            Err(err) => jobs::post(hwnd, JobEvent::Error(JobErrorEvent { job_id: id, code: err.code, message: err.message })),
        }
    });
    Ok(job_id)
}

/// 아카이브 편집(add/remove) 작업 → job_id, 결과는 Done/Error, 기존 항목 = 재압축 없이 복사, 7z/zip/tar 만
pub fn start_edit(
    hwnd: isize,
    archive: String,
    add: Vec<String>,
    remove: Vec<String>,
    password: Option<String>,
) -> Result<String, ZipManiaError> {
    let password = password.or_else(|| session_pw_get(&archive));
    let job_id = JOBS.next_id();
    let cancel = JOBS.start(&job_id, JobInfo { kind: "edit", target: archive.clone(), owner: hwnd.to_string() })?;
    let job = JobGuard::new(job_id.clone());
    let id = job_id.clone();
    std::thread::spawn(move || {
        let job = job;
        let router = Router::new();
        let mut on_progress = jobs::progress_emitter(hwnd, id.clone());
        let opts = EditOptions { archive: archive.clone(), add, remove, password: password.clone() };
        let result = router.for_archive(&archive).edit(&opts, &mut on_progress, cancel);
        job.release();
        if let (Some(pw), CreateResult::Done { .. }) = (&password, &result) {
            session_pw_set(&archive, pw);
        }
        jobs::post(hwnd, create_event(&id, result));
    });
    Ok(job_id)
}

/// 미리보기용 내부 이미지 바이트(워커) → JobEvent::Preview, 상한은 실제 풀린 바이트 기준
pub fn read_preview(hwnd: isize, archive: String, inner: String) {
    std::thread::spawn(move || {
        let password = session_pw_get(&archive);
        let result = router()
            .for_archive(&archive)
            .read_entry_to_memory(&archive, &inner, password.as_deref())
            .and_then(|bytes| {
                if bytes.len() as u64 > PREVIEW_MAX_BYTES {
                    Err(ZipManiaError::new(
                        "too_large",
                        format!("미리보기 상한({} MiB)을 넘는 파일입니다.", PREVIEW_MAX_BYTES / (1024 * 1024)),
                    ))
                } else {
                    Ok(bytes)
                }
            })
            .map_err(fault);
        jobs::post(hwnd, JobEvent::Preview { archive, inner, result });
    });
}

/// 항목을 세션 캐시(Ara_<랜덤>/<해시>/<압축 파일명>/<내부경로>)에 풀고 실행(워커) → JobEvent::EntryReady
/// 푼 것이 아카이브면 실행하지 않고 Some(경로), 이미 풀린 항목은 재사용, password = 암호 재질의 값
pub fn open_entry(hwnd: isize, archive: String, inner: String, password: Option<String>) {
    std::thread::spawn(move || {
        let result = open_entry_inner(hwnd, &archive, &inner, password).map_err(fault);
        jobs::post(hwnd, JobEvent::EntryReady { archive, inner, result });
    });
}

fn open_entry_inner(hwnd: isize, archive: &str, inner: &str, password: Option<String>) -> Result<Option<String>, ZipManiaError> {
    let password = password.or_else(|| session_pw_get(archive));
    let base = crate::cache::archive_temp_dir(archive);
    let Some(dest_file) = crate::cache::inner_dest_path(&base, inner) else {
        return Err(ZipManiaError::new("unsafe_path", format!("허용되지 않는 경로: {inner}")));
    };
    if !dest_file.is_file() {
        if let Some(parent) = dest_file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ZipManiaError::new("io_error", format!("임시 폴더를 만들지 못했습니다: {e}")))?;
        }
        // 대상을 지우지 않는다, 백엔드가 StagedFile 로 쓰므로 그 자리의 파일은 정상 캐시다
        router().for_archive(archive).extract_entry_to_file(archive, inner, &dest_file, password.as_deref())?;
        if let Some(pw) = &password {
            session_pw_set(archive, pw);
        }
    }
    let dest = dest_file.to_string_lossy().to_string();
    // 아카이브 외부 반출 금지, 다른 압축 프로그램으로 이관하지 않고 우리 창으로
    if zipmania_archive::is_archive_path(&dest) {
        return Ok(Some(dest));
    }
    crate::fsdir::run_default(&dest_file, hwnd).map_err(|m| ZipManiaError::new("io_error", m))?;
    Ok(None)
}
