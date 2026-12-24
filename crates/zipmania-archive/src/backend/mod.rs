//! 압축 백엔드 추상화, ArchiveBackend + 확장자(읽기), 출력 포맷(쓰기)으로 고르는 Router
//! 새 엔진 = 트레이트 구현 1개 + 등록 1줄, (D3.5)

/// 자체 엔진 KPack, Windows, macOS 전용 (D3.32, D3.37)
/// 타 플랫폼: 컴파일 제외 → Router 가 unsupported 반환
#[cfg(any(windows, target_os = "macos"))]
pub mod kpack;
/// 시험 대조용 7z.exe 명령 백엔드 (D3.37)
#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) mod seven_cli;
/// 엔진 계약 시험
#[cfg(all(test, any(windows, target_os = "macos")))]
mod engine_tests;
pub mod unegg;
pub mod unzip;

use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::error::ZipManiaError;
use crate::formats::{CompressFormat, OverwriteMode, ScanFn};
use crate::models::{ArchiveEntry, ScanEntry, TestEntry};

/// 해제 옵션
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub archive: String,
    pub dest: String,
    pub keep_paths: bool,
    pub overwrite: OverwriteMode,
    pub password: Option<String>,
    pub selected: Vec<String>,
    pub decisions: std::collections::HashMap<String, OverwriteMode>,
}

/// 압축 생성 옵션, zip_aes = zip 암호를 AES-256 으로(거짓 = ZipCrypto), 다른 형식은 무시
#[derive(Debug, Clone)]
pub struct CreateOptions {
    pub output: String,
    pub inputs: Vec<String>,
    pub format: CompressFormat,
    pub level: u8,
    pub password: Option<String>,
    pub encrypt_names: bool,
    pub zip_aes: bool,
    pub volume: Option<u64>,
    pub threads: Option<u32>,
}

/// 누락 사유, 프런트가 missing.<reason> 으로 번역, 사람이 읽을 문장 미포함
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MissingReason {
    UnsafePath,
    SizeMismatch,
    CreateDir,
    CreateFile,
    Write,
    Commit,
    Read,
    Link,
    Stat,
    DirRead,
    EntryRead,
    Missing,
    Unnamed,
}

/// 산출물에 담기지 못한 항목 하나, detail = OS 오류 원문/보조 숫자(번역 대상 아님)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingItem {
    pub path: String,
    pub reason: MissingReason,
    pub detail: Option<String>,
}

impl MissingItem {
    /// 사유만 있는 항목
    pub fn new(path: impl Into<String>, reason: MissingReason) -> Self {
        MissingItem { path: path.into(), reason, detail: None }
    }

    /// 사유 + 보조 문자열(OS 오류 원문 등)
    pub fn detailed(
        path: impl Into<String>,
        reason: MissingReason,
        detail: impl Into<String>,
    ) -> Self {
        MissingItem { path: path.into(), reason, detail: Some(detail.into()) }
    }
}

/// 이벤트에 싣는 누락 목록 상한, 넘는 만큼은 missing_total 로만 보고 (D3.6)
pub const MISSING_CAP: usize = 50;

/// 누락 목록 → (상한만큼 자른 목록, 자르기 전 개수)
fn cap_missing(mut missing: Vec<MissingItem>) -> (Vec<MissingItem>, usize) {
    let total = missing.len();
    missing.truncate(MISSING_CAP);
    (missing, total)
}

/// 해제 결과, 앱이 job:done / job:error 로 변환
pub enum ExtractResult {
    /// status = ok / warning(항목이 빠짐) / canceled, missing 이 비지 않으면 반드시 warning
    Done {
        status: &'static str,
        missing: Vec<MissingItem>,
        missing_total: usize,
    },
    Failed(ZipManiaError),
}

impl ExtractResult {
    /// 누락 유무로 ok/warning 판정, 상한 적용
    pub fn finish(missing: Vec<MissingItem>) -> Self {
        let status = if missing.is_empty() { "ok" } else { "warning" };
        let (missing, missing_total) = cap_missing(missing);
        ExtractResult::Done { status, missing, missing_total }
    }

    /// 취소 마감
    pub fn canceled() -> Self {
        ExtractResult::Done { status: "canceled", missing: Vec::new(), missing_total: 0 }
    }
}

/// 아카이브 편집 옵션, 항목 추가/삭제
#[derive(Debug, Clone)]
pub struct EditOptions {
    pub archive: String,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub password: Option<String>,
}

/// 편집 전 암호 확인에 풀어 보는 최대 바이트
pub(crate) const PW_CHECK_BYTES: u64 = 1024 * 1024;

/// 압축 결과, 앱이 job:done / job:error 로 변환
pub enum CreateResult {
    /// status = ok / warning(항목이 빠짐) / canceled, missing 이 비지 않으면 반드시 warning
    Done {
        status: &'static str,
        missing: Vec<MissingItem>,
        missing_total: usize,
    },
    Failed(ZipManiaError),
}

impl CreateResult {
    /// 누락 유무로 ok/warning 판정, 상한 적용
    pub fn finish(missing: Vec<MissingItem>) -> Self {
        let status = if missing.is_empty() { "ok" } else { "warning" };
        let (missing, missing_total) = cap_missing(missing);
        CreateResult::Done { status, missing, missing_total }
    }

    /// 취소 마감
    pub fn canceled() -> Self {
        CreateResult::Done { status: "canceled", missing: Vec::new(), missing_total: 0 }
    }
}

/// 진행 상황, done/total = 바이트(7z 는 엔진이 세는 작업량 단위), total 0 = 미상
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub percent: u8,
    pub current_file: Option<String>,
    pub done: u64,
    pub total: u64,
}

impl Progress {
    /// 처리량에서 percent 산출, total 0 이면 0
    pub fn new(done: u64, total: u64, current_file: Option<String>) -> Self {
        let percent = if total == 0 {
            0
        } else {
            ((done.saturating_mul(100)) / total).min(100) as u8
        };
        Progress { percent, current_file, done, total }
    }

    /// 마감(100%), 작은 작업은 진행 콜백이 한 번도 오지 않으므로 끝에서 1회
    pub fn finished(total: u64) -> Self {
        Progress { percent: 100, current_file: None, done: total, total }
    }
}

/// 제네릭 아닌 트레이트 객체 = dyn ArchiveBackend 객체 안전성
pub type ProgressFn<'a> = dyn FnMut(Progress) + 'a;

/// 압축 백엔드 공통 인터페이스, 라우팅 후 앱은 이것만 호출
/// Send + Sync = 소비자가 Router 를 static(OnceLock)으로 들기 위함
pub trait ArchiveBackend: Send + Sync {
    /// kpack, unegg 등
    fn id(&self) -> &'static str;
    /// 소문자, 점 없음
    fn read_exts(&self) -> &'static [&'static str];
    /// 소문자, 점 없음
    fn write_exts(&self) -> &'static [&'static str];

    /// 확장자 미상 파일 담당 여부, 내용(시그니처) 탐지 가능한 엔진만 true
    /// read_exts 밖의 파일 → 이 값이 참인 첫 백엔드, 없으면 unsupported
    fn accepts_unknown(&self) -> bool {
        false
    }

    /// 상태줄 표시용, 버전 개념 없는 백엔드는 기본 구현대로 오류
    fn engine_version(&self) -> Result<String, ZipManiaError> {
        Err(ZipManiaError::new(
            "unsupported",
            "이 백엔드는 버전 정보를 제공하지 않습니다.",
        ))
    }

    fn list(&self, archive: &str, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError>;

    fn extract(
        &self,
        opts: &ExtractOptions,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> ExtractResult;

    fn create(
        &self,
        opts: &CreateOptions,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> CreateResult;

    /// 편집, 기존 항목 = 재압축 없이 복사, 추가분만 새로 압축, 7z, zip, tar 만
    fn edit(
        &self,
        opts: &EditOptions,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> CreateResult {
        let _ = (on_progress, cancel);
        let _ = opts;
        CreateResult::Failed(ZipManiaError::new(
            "unsupported",
            "이 형식은 편집을 지원하지 않습니다.",
        ))
    }

    fn test(&self, archive: &str, password: Option<&str>) -> Result<(), ZipManiaError>;

    /// 무결성 테스트(상세), 암호 문제 = 전역 오류, 개별 파일 손상 = 항목 ok=false(실패 아닌 결과)
    /// 기본 구현 = test + 빈 목록
    fn test_report(
        &self,
        archive: &str,
        password: Option<&str>,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<TestEntry>, ZipManiaError> {
        let _ = (on_progress, cancel);
        self.test(archive, password)?;
        Ok(Vec::new())
    }

    /// 바이러스 검사(AMSI), 파일별 메모리 해제(max_size 미만) → 콜백, 7z 만
    fn scan_report(
        &self,
        archive: &str,
        password: Option<&str>,
        max_size: u64,
        scan: ScanFn,
        on_progress: &mut ProgressFn<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<ScanEntry>, ZipManiaError> {
        let _ = (archive, password, max_size, scan, on_progress, cancel);
        Err(ZipManiaError::new(
            "unsupported",
            "이 형식은 바이러스 검사를 지원하지 않습니다.",
        ))
    }

    /// 뷰어용, 임시 해제 없이 내부 파일 1개의 바이트
    fn read_entry_to_memory(
        &self,
        archive: &str,
        inner_path: &str,
        password: Option<&str>,
    ) -> Result<Vec<u8>, ZipManiaError>;

    /// 경로 없는 소비자용, 이미 열린 파일의 목록, 호출마다 새로 연 파일 1개 (D3.5)
    fn list_file(&self, file: File, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        let _ = (file, password);
        Err(unsupported_file())
    }

    /// 경로 없는 소비자용, 이미 열린 파일의 항목 1개 → 바이트, 호출마다 새로 연 파일 1개 (D3.5)
    fn read_entry_from_file(
        &self,
        file: File,
        inner_path: &str,
        password: Option<&str>,
    ) -> Result<Vec<u8>, ZipManiaError> {
        let _ = (file, inner_path, password);
        Err(unsupported_file())
    }

    /// 경로 없는 소비자용, 이미 열린 파일의 항목 1개 → 파일 스트리밍 추출(메모리 전체 적재 없음), 월드뷰의 압축 안 압축 (D3.5)
    fn extract_entry_from_file_to_file(
        &self,
        file: File,
        inner_path: &str,
        dest_file: &Path,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let _ = (file, inner_path, dest_file, password);
        Err(unsupported_file())
    }

    /// 드래그용, 단일 항목 → 파일 스트리밍 추출(메모리 전체 적재 없음), 대용량 Shell DnD 지연 렌더링
    fn extract_entry_to_file(
        &self,
        archive: &str,
        inner_path: &str,
        dest_file: &Path,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let _ = (archive, inner_path, dest_file, password);
        Err(ZipManiaError::new(
            "unsupported",
            "이 형식은 단일 항목 파일 추출을 지원하지 않습니다.",
        ))
    }

    /// 드래그용, 단일 항목 → 임의 writer, 임시 파일, 전체 메모리 없음
    fn extract_entry_to_writer(
        &self,
        archive: &str,
        inner_path: &str,
        writer: Box<dyn std::io::Write + Send>,
        password: Option<&str>,
    ) -> Result<(), ZipManiaError> {
        let _ = (archive, inner_path, writer, password);
        Err(ZipManiaError::new(
            "unsupported",
            "이 형식은 단일 항목 스트리밍 추출을 지원하지 않습니다.",
        ))
    }

    /// 해제 전 충돌 검사, 목록 vs 대상 폴더 → 이미 있는 파일의 내부 경로
    /// 목록만 쓰므로 백엔드 공통 기본 구현
    fn find_conflicts(
        &self,
        archive: &str,
        dest: &str,
        keep_paths: bool,
        selected: &[String],
        password: Option<&str>,
    ) -> Result<Vec<String>, ZipManiaError> {
        let entries = self.list(archive, password)?;
        Ok(compute_conflicts(&entries, dest, keep_paths, selected))
    }
}

/// 옛 인코딩 이름이 있는 아카이브의 현재 이름 인코딩, 없거나 해당 없는 형식 = None (D3.25)
pub fn name_encoding(archive: &str) -> Option<crate::names::NameEnc> {
    let ext = crate::formats::ext_of(archive);
    if crate::formats::UNZIP_EXTS.contains(&ext.as_str()) {
        unzip::name_encoding(archive)
    } else if crate::formats::UNEGG_EXTS.contains(&ext.as_str()) {
        unegg::name_encoding(archive)
    } else {
        #[cfg(any(windows, target_os = "macos"))]
        if crate::formats::KPACK_EXTS.contains(&ext.as_str()) || !crate::formats::READ_EXTS.contains(&ext.as_str()) {
            return kpack::name_encoding(archive);
        }
        None
    }
}

/// 충돌 목록 계산(엔진 무관 순수 로직)
/// selected 빈 값 = 전체, 있으면 그 경로(폴더는 하위 포함)만
/// 대상 = keep_paths ? dest/<내부경로> : dest/<파일명>, 반환 = / 정규화 내부 경로(UI 표시용)
pub fn compute_conflicts(
    entries: &[ArchiveEntry],
    dest: &str,
    keep_paths: bool,
    selected: &[String],
) -> Vec<String> {
    // 비면 전체
    let sel_norm: Vec<String> = selected.iter().map(|s| s.replace('\\', "/")).collect();

    let dest_path = Path::new(dest);
    let mut conflicts = Vec::new();

    for e in entries {
        if e.is_dir {
            continue;
        }
        let path_norm = e.path.replace('\\', "/");

        // 선택 경로 자신 또는 그 하위만
        if !sel_norm.is_empty() {
            let in_scope = sel_norm
                .iter()
                .any(|s| path_norm == *s || path_norm.starts_with(&format!("{s}/")));
            if !in_scope {
                continue;
            }
        }

        // 대상 파일 경로 계산
        let rel = if keep_paths {
            path_norm.clone()
        } else {
            // 평면 = 파일명만
            path_norm.rsplit('/').next().unwrap_or(&path_norm).to_string()
        };
        // 해제와 같은 정규화 필수 — 아니면 미리보기와 실제 결과가 어긋남
        // 정규화 실패 항목은 해제도 건너뜀 → 충돌 아님
        let target = match crate::paths::sanitize(&rel)
            .and_then(|r| crate::paths::resolve_under(dest_path, &r))
        {
            Ok(t) => t,
            Err(_) => continue,
        };
        if target.exists() {
            conflicts.push(path_norm);
        }
    }

    conflicts
}

/// 무담당 확장자용 자리표시자, 전부 unsupported
/// 백엔드 0개인 플랫폼에서도 크레이트 컴파일 + 오류 반환 보장
pub struct Unsupported;

impl ArchiveBackend for Unsupported {
    fn id(&self) -> &'static str {
        "none"
    }
    fn read_exts(&self) -> &'static [&'static str] {
        &[]
    }
    fn write_exts(&self) -> &'static [&'static str] {
        &[]
    }
    fn list(&self, _a: &str, _p: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        Err(unsupported_here())
    }
    fn extract(
        &self,
        _o: &ExtractOptions,
        _pr: &mut ProgressFn<'_>,
        _c: Arc<AtomicBool>,
    ) -> ExtractResult {
        ExtractResult::Failed(unsupported_here())
    }
    fn create(
        &self,
        _o: &CreateOptions,
        _pr: &mut ProgressFn<'_>,
        _c: Arc<AtomicBool>,
    ) -> CreateResult {
        CreateResult::Failed(unsupported_here())
    }
    fn test(&self, _a: &str, _p: Option<&str>) -> Result<(), ZipManiaError> {
        Err(unsupported_here())
    }
    fn read_entry_to_memory(
        &self,
        _a: &str,
        _i: &str,
        _p: Option<&str>,
    ) -> Result<Vec<u8>, ZipManiaError> {
        Err(unsupported_here())
    }
}

fn unsupported_file() -> ZipManiaError {
    ZipManiaError::new(
        "unsupported",
        "이 형식은 열린 파일로 읽기를 지원하지 않습니다.",
    )
}

fn unsupported_here() -> ZipManiaError {
    ZipManiaError::new(
        "unsupported",
        "이 형식을 처리할 압축 엔진이 없습니다.",
    )
}

// ─────────────────────────── 백엔드 등록 (이식 지점) ───────────────────────────
// 새 엔진 = backend/<엔진>.rs 구현 + default_backends 에 push 한 줄(내용 탐지가 되면
// accepts_unknown() = true), 앱, UI, commands.rs 는 바뀌지 않는다

/// 이 빌드의 백엔드 목록, 앞일수록 우선
/// Windows, macOS = Kpack 보유, Linux = 슬롯 빔 → 읽기 Unsupported, (D3.5)
fn default_backends() -> Vec<Box<dyn ArchiveBackend>> {
    #[allow(unused_mut)]
    let mut v: Vec<Box<dyn ArchiveBackend>> = Vec::new();

    // ZIP 계열 순수 Rust 백엔드, Kpack 보다 앞 필수 — 뒤에 두면 Kpack 이 확장자를 가로챔
    // 분할, 손상, 못 읽는 방식 zip 은 라우터가 아니라 이 백엔드 안에서 KPack zip 으로 위임 (D3.36)
    #[cfg(any(windows, target_os = "macos"))]
    v.push(Box::new(unzip::Unzip::with_fallback(Box::new(kpack::Kpack::new()))));
    #[cfg(not(any(windows, target_os = "macos")))]
    v.push(Box::new(unzip::Unzip::new()));

    // 자체 엔진 KPack, 나머지 형식 전부 + 확장자 미상, 7z/tar 쓰기 (D3.32, D3.37)
    #[cfg(any(windows, target_os = "macos"))]
    v.push(Box::new(kpack::Kpack::new()));

    // egg/alz 순수 Rust 백엔드, 잔여 항목 = (D3.9)
    v.push(Box::new(unegg::Unegg::new()));
    v
}

/// 확장자 → 백엔드 라우터, 등록 순서대로 탐색
/// 미선언 확장자 → accepts_unknown 인 첫 백엔드 → 없으면 Unsupported
/// 백엔드 구성은 플랫폼별로 달라도 공개 API 는 동일
pub struct Router {
    backends: Vec<Box<dyn ArchiveBackend>>,
    none: Unsupported,
}

impl Default for Router {
    fn default() -> Self {
        Router::new()
    }
}

impl Router {
    /// 기본 구성
    pub fn new() -> Self {
        Router::with_backends(default_backends())
    }

    /// 테스트, 특수 구성용 직접 주입, 앞일수록 우선
    pub fn with_backends(backends: Vec<Box<dyn ArchiveBackend>>) -> Self {
        Router {
            backends,
            none: Unsupported,
        }
    }

    /// 등록된 백엔드 식별자 목록(진단용)
    pub fn backend_ids(&self) -> Vec<&'static str> {
        self.backends.iter().map(|b| b.id()).collect()
    }

    /// 버전을 아는 첫 백엔드의 값, 상태줄 표시용
    pub fn engine_version(&self) -> Result<String, ZipManiaError> {
        for b in &self.backends {
            if let Ok(v) = b.engine_version() {
                return Ok(v);
            }
        }
        Err(ZipManiaError::new(
            "unsupported",
            "사용 가능한 압축 엔진이 없습니다.",
        ))
    }

    /// 확장자 → 읽기, 해제 백엔드
    pub fn for_archive(&self, archive: &str) -> &dyn ArchiveBackend {
        self.pick(&crate::formats::ext_of(archive), Capability::Read)
    }

    /// 출력 포맷 문자열 → 쓰기 백엔드
    pub fn for_format(&self, format: &str) -> &dyn ArchiveBackend {
        self.pick(&format.to_ascii_lowercase(), Capability::Write)
    }

    /// 확장자 → 백엔드
    /// 읽기: 선언 백엔드 → 내용 탐지 가능 백엔드
    /// 쓰기: 생성 가능 백엔드 → 그 포맷을 읽는 백엔드, 내용 탐지 폴백 금지, (D3.5)
    fn pick(&self, ext: &str, cap: Capability) -> &dyn ArchiveBackend {
        let find = |f: &dyn Fn(&dyn ArchiveBackend) -> bool| {
            self.backends.iter().find(|b| f(b.as_ref())).map(|b| b.as_ref())
        };
        match cap {
            Capability::Read => find(&|b| b.read_exts().contains(&ext))
                .or_else(|| find(&|b| b.accepts_unknown()))
                .unwrap_or(&self.none),
            Capability::Write => find(&|b| b.write_exts().contains(&ext))
                .or_else(|| find(&|b| b.read_exts().contains(&ext)))
                .unwrap_or(&self.none),
        }
    }
}

/// 백엔드 선택 시 요구 능력
#[derive(Clone, Copy)]
enum Capability {
    Read,
    Write,
}

// 백엔드 추가에도 선택 규칙 고정, 가짜 백엔드라 플랫폼 무관

#[cfg(test)]
mod router_tests {
    use super::*;

    /// 선언 확장자만 다른 가짜 백엔드
    struct Fake {
        id: &'static str,
        read: &'static [&'static str],
        write: &'static [&'static str],
        unknown: bool,
    }

    impl ArchiveBackend for Fake {
        fn id(&self) -> &'static str {
            self.id
        }
        fn read_exts(&self) -> &'static [&'static str] {
            self.read
        }
        fn write_exts(&self) -> &'static [&'static str] {
            self.write
        }
        fn accepts_unknown(&self) -> bool {
            self.unknown
        }
        fn list(&self, _a: &str, _p: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
            Ok(Vec::new())
        }
        fn extract(
            &self,
            _o: &ExtractOptions,
            _pr: &mut ProgressFn<'_>,
            _c: Arc<AtomicBool>,
        ) -> ExtractResult {
            ExtractResult::finish(Vec::new())
        }
        fn create(
            &self,
            _o: &CreateOptions,
            _pr: &mut ProgressFn<'_>,
            _c: Arc<AtomicBool>,
        ) -> CreateResult {
            CreateResult::finish(Vec::new())
        }
        fn test(&self, _a: &str, _p: Option<&str>) -> Result<(), ZipManiaError> {
            Ok(())
        }
        fn read_entry_to_memory(
            &self,
            _a: &str,
            _i: &str,
            _p: Option<&str>,
        ) -> Result<Vec<u8>, ZipManiaError> {
            Ok(Vec::new())
        }
    }

    /// 주 엔진(내용 탐지 가능) + 자리표시자 엔진 구성
    fn router() -> Router {
        Router::with_backends(vec![
            Box::new(Fake { id: "main", read: &["7z", "zip"], write: &["7z", "zip"], unknown: true }),
            Box::new(Fake { id: "alt", read: &["egg"], write: &[], unknown: false }),
        ])
    }

    #[test]
    fn 읽기는_확장자를_선언한_백엔드로_간다() {
        assert_eq!(router().for_archive("a.egg").id(), "alt");
        assert_eq!(router().for_archive("a.7z").id(), "main");
        assert_eq!(router().for_archive("A.ZIP").id(), "main"); // 대소문자 무관
    }

    #[test]
    fn 모르는_확장자는_내용탐지_백엔드가_맡는다() {
        // 미선언 파일 → 시그니처 판별
        assert_eq!(router().for_archive("확장자없음").id(), "main");
        assert_eq!(router().for_archive("a.unknown").id(), "main");
    }

    #[test]
    fn 내용탐지_백엔드가_없으면_미지원() {
        let r = Router::with_backends(vec![Box::new(Fake {
            id: "alt",
            read: &["egg"],
            write: &[],
            unknown: false,
        })]);
        assert_eq!(r.for_archive("a.unknown").id(), "none");
    }

    #[test]
    fn 생성은_생성가능_백엔드로_간다() {
        assert_eq!(router().for_format("zip").id(), "main");
    }

    #[test]
    fn 생성_미지원_포맷은_그_포맷을_읽는_백엔드가_받는다() {
        // egg 생성 가능 백엔드 없음 → 7z 아니라 포맷 주인(alt)이 받아야 함
        assert_eq!(router().for_format("egg").id(), "alt");
    }

    #[test]
    fn 아무도_모르는_포맷_생성은_미지원() {
        assert_eq!(router().for_format("모름").id(), "none");
    }

    #[test]
    fn 라우터는_static_으로_보관할_수_있다() {
        // 소비자의 static R: OnceLock<Router> 사용 보장
        // ArchiveBackend: Send + Sync 바운드가 빠지면 여기서 컴파일 실패
        fn 공유가능<T: Send + Sync>() {}
        공유가능::<Router>();

        static R: std::sync::OnceLock<Router> = std::sync::OnceLock::new();
        let r = R.get_or_init(Router::new);
        // 2번째 호출이 같은 인스턴스인가 = 1회만 구성되는가
        assert!(std::ptr::eq(r, R.get().unwrap()));
    }

    #[test]
    fn 백엔드가_하나도_없어도_동작한다() {
        // 이식 초기(백엔드 미구현) → 패닉 없이 unsupported
        let r = Router::with_backends(Vec::new());
        assert_eq!(r.for_archive("a.7z").id(), "none");
        assert!(r.for_archive("a.7z").list("a.7z", None).is_err());
        assert!(r.engine_version().is_err());
    }
}

// 슬롯 빈 플랫폼(macOS, Linux) 계약: Router 생성 패닉 없음 + 요청은 unsupported
// 슬롯을 채우면 이 테스트 갱신

#[cfg(test)]
mod platform_tests {
    use super::*;

    fn default_router() -> Router {
        Router::new()
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn 주_엔진_플랫폼은_kpack_을_등록한다() {
        let ids = default_router().backend_ids();
        assert_eq!(ids, ["unzip", "kpack", "unegg"], "등록된 백엔드");
        // 이미지, 확장자 미상도 KPack (D3.35)
        assert_eq!(default_router().for_archive("a.iso").id(), "kpack");
        assert_eq!(default_router().for_archive("확장자없음").id(), "kpack");
    }

    #[test]
    #[cfg(not(any(windows, target_os = "macos")))]
    fn 슬롯이_빈_플랫폼은_미지원으로_떨어진다() {
        // Linux: 주 엔진 슬롯 빈 현재 상태의 계약
        let r = default_router();
        assert_eq!(r.for_archive("a.7z").id(), "none");
        assert!(r.for_archive("a.7z").list("a.7z", None).is_err());
        assert!(r.engine_version().is_err());
        // egg/alz 는 플랫폼 무관 등록
        assert_eq!(r.for_archive("a.egg").id(), "unegg");
    }

    /// 상태줄 엔진 버전 = KPack (D3.37)
    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn 엔진_버전은_kpack_을_가리킨다() {
        let v = default_router().engine_version().expect("엔진 버전을 못 읽었다");
        assert!(v.starts_with("KPack "), "엉뚱한 엔진: {v}");
    }

    #[test]
    fn 라우터_생성은_어느_플랫폼에서도_패닉하지_않는다() {
        let _ = default_router().backend_ids();
    }
}

// ────────────────── egg/alz 가 unegg 백엔드로 가는지 확인 ──────────────────

#[cfg(test)]
mod unegg_routing_tests {
    use super::*;

    #[test]
    fn egg_와_alz_는_unegg_백엔드가_맡는다() {
        // 앞 백엔드가 egg/alz 를 선언하면 여기서 그 id 가 나옴
        let r = Router::new();
        assert_eq!(r.for_archive("a.egg").id(), "unegg");
        assert_eq!(r.for_archive("a.alz").id(), "unegg");
        assert_eq!(r.for_archive("A.EGG").id(), "unegg"); // 대소문자 무관
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn 나머지_확장자는_kpack_백엔드가_맡는다() {
        let r = Router::new();
        assert_eq!(r.for_archive("a.7z").id(), "kpack");
        assert_eq!(r.for_archive("a.rar").id(), "kpack");
        assert_eq!(r.for_archive("a.iso").id(), "kpack");
    }

    /// zip 계열 = unzip 전담, Kpack 보다 뒤에 등록되면 영영 호출 안 됨 → 등록 순서 역전 검사
    #[test]
    fn zip_계열은_unzip_백엔드가_맡는다() {
        let r = Router::new();
        for p in ["a.zip", "a.zipx", "a.jar", "a.cbz", "A.ZIP"] {
            assert_eq!(r.for_archive(p).id(), "unzip", "{p}");
        }
        assert_eq!(r.for_format("zip").id(), "unzip");
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn xz_는_kpack_백엔드가_맡는다() {
        let r = Router::new();
        for p in ["a.xz", "a.txz", "A.TAR.XZ"] {
            assert_eq!(r.for_archive(p).id(), "kpack", "{p}");
        }
    }

    #[test]
    fn egg_생성은_unegg_가_받아_거부한다() {
        // Kpack 이 .egg 생성 시도하면 안 됨
        let r = Router::new();
        assert_eq!(r.for_format("egg").id(), "unegg");
    }
}

/// 마감 판정 — ok 는 "전부 담겼다", 앱이 그 값으로 원본 삭제 (D3.5)
#[cfg(test)]
mod finish_tests {
    use super::*;

    #[test]
    fn 빠진_항목이_있으면_ok_가_아니다() {
        let m = vec![MissingItem::new("a.txt", MissingReason::Link)];
        match ExtractResult::finish(m) {
            ExtractResult::Done { status, missing, missing_total } => {
                assert_eq!(status, "warning", "빠진 항목이 있는데 ok 로 마감했다");
                assert_eq!(missing.len(), 1);
                assert_eq!(missing_total, 1);
            }
            ExtractResult::Failed(e) => panic!("실패로 마감: {}", e.code),
        }
        match CreateResult::finish(vec![MissingItem::new("a.txt", MissingReason::Missing)]) {
            CreateResult::Done { status, .. } => assert_eq!(status, "warning"),
            CreateResult::Failed(e) => panic!("실패로 마감: {}", e.code),
        }
    }

    #[test]
    fn 빠진_것이_없으면_ok() {
        match ExtractResult::finish(Vec::new()) {
            ExtractResult::Done { status, missing, missing_total } => {
                assert_eq!(status, "ok");
                assert!(missing.is_empty());
                assert_eq!(missing_total, 0);
            }
            ExtractResult::Failed(e) => panic!("실패로 마감: {}", e.code),
        }
    }

    /// 상한을 넘겨도 개수는 보고 — 조용히 자르면 "그만큼만 빠졌다" 로 읽힌다
    #[test]
    fn 상한을_넘으면_개수를_따로_보고한다() {
        let n = MISSING_CAP + 7;
        let m: Vec<MissingItem> = (0..n)
            .map(|i| MissingItem::new(format!("f{i}.txt"), MissingReason::Read))
            .collect();
        match ExtractResult::finish(m) {
            ExtractResult::Done { missing, missing_total, .. } => {
                assert_eq!(missing.len(), MISSING_CAP, "상한을 넘겨 실었다");
                assert_eq!(missing_total, n, "자르기 전 개수를 잃었다");
            }
            ExtractResult::Failed(e) => panic!("실패로 마감: {}", e.code),
        }
    }

    #[test]
    fn 취소는_빠진_항목을_싣지_않는다() {
        match ExtractResult::canceled() {
            ExtractResult::Done { status, missing, missing_total } => {
                assert_eq!(status, "canceled");
                assert!(missing.is_empty());
                assert_eq!(missing_total, 0);
            }
            ExtractResult::Failed(e) => panic!("실패로 마감: {}", e.code),
        }
    }
}
