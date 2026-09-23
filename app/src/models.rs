//! 창 사이, 워커 → 창 사이의 값 구조체, 목록 항목은 zipmania-archive 몫


use zipmania_archive::MissingItem;

/// 작업 진행률, done/total = 바이트, 0 = 미상, 속도/남은 시간은 화면이 계산
#[derive(Debug, Clone)]
pub struct JobProgress {
    pub job_id: String,
    pub percent: u8,
    pub current_file: String,
    pub done: u64,
    pub total: u64,
}

/// 작업 완료, status = ok, warning(빠진 항목), canceled(부분 파일 잔존 가능)
/// missing = 빠진 항목(상한 MISSING_CAP), missing_total = 자르기 전 개수, 문장은 화면이 조립
#[derive(Debug, Clone)]
pub struct JobDone {
    pub job_id: String,
    pub status: String,
    pub missing: Vec<MissingItem>,
    pub missing_total: usize,
}

/// 작업 오류, code = ZipManiaError 체계
#[derive(Debug, Clone)]
pub struct JobErrorEvent {
    pub job_id: String,
    pub code: String,
    pub message: String,
}

/// 해제 창 초기 컨텍스트, batch 가 비어 있지 않으면 각각 풀기, auto_start + dest = 빠른 해제(폼 생략)
#[derive(Debug, Clone, Default)]
pub struct ExtractContext {
    pub archive: String,
    pub selected: Vec<String>,
    pub auto_start: bool,
    pub dest: Option<String>,
    pub batch: Vec<ExtractBatchItem>,
    pub flatten: bool,
}

/// 각각 풀기 항목, dest = 최종 대상 폴더(하위 폴더 반영됨)
#[derive(Debug, Clone)]
pub struct ExtractBatchItem {
    pub archive: String,
    pub dest: String,
}

/// 디렉터리 트리 노드, 파일 제외, 지연 로딩
#[derive(Debug, Clone)]
pub struct DirNode {
    pub name: String,
    pub path: String,
    pub has_children: bool,
}

/// 바로가기 항목, kind = desktop/downloads/documents/pictures/music/drive, icon = PNG 바이트
#[derive(Debug, Clone)]
pub struct QuickAccess {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub icon: Option<Vec<u8>>,
}

/// 압축 창 요청, 일반 = inputs 만, 즉시 zip = format, output, auto_start 까지
/// level, password, volume, verify, delete_sources = 명령줄(c ...) 전용, None/false = 폼 기본값
#[derive(Debug, Clone, Default)]
pub struct CompressLaunch {
    pub inputs: Vec<String>,
    pub format: Option<String>,
    pub output: Option<String>,
    pub auto_start: bool,
    pub batch: Vec<CompressBatchItem>,
    pub level: Option<u8>,
    pub password: Option<String>,
    pub volume: Option<u64>,
    pub verify: bool,
    pub delete_sources: bool,
}

/// 각각 압축 항목, 원본 하나 → 출력 아카이브 하나
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompressBatchItem {
    pub input: String,
    pub output: String,
}
