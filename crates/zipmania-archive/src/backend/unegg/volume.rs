//! 분할 EGG 볼륨 세트, 같은 폴더 .egg 의 header id 사슬로 찾기, 2번째부터 볼륨 머리 떼고 이어 붙이기 (D3.9)
//!
//! [vol1] 머리(헤더 + 분할 필드 prev=0 next=B + END) 데이터 ...
//! [vol2] 머리(id=B, prev=A next=C) 이어지는 데이터 ...
//! [volN] 머리(next=0) 이어지는 데이터 ... footer

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::error::ZipManiaError;

use super::egg::{self, Head};

/// 볼륨 수 상한, 손상 파일 순환 방어
const MAX_VOLUMES: usize = 10_000;
/// 머리 판정용 첫 읽기, 확장필드가 길면 PROBE_MAX 까지 재시도
const PROBE_BYTES: usize = 4096;
const PROBE_MAX: usize = 1 << 20;

/// 볼륨 하나 = 경로 + 머리
#[derive(Debug, Clone)]
pub struct Volume {
    pub path: PathBuf,
    pub head: Head,
}

/// 파일 머리 읽기, EGG 아님 또는 읽기 실패 = None
pub fn probe(path: &Path) -> Option<Head> {
    let mut f = File::open(path).ok()?;
    let mut want = PROBE_BYTES;
    loop {
        let mut buf = Vec::with_capacity(want);
        f.seek(SeekFrom::Start(0)).ok()?;
        (&mut f).take(want as u64).read_to_end(&mut buf).ok()?;
        if !egg::sniff(&buf) {
            return None;
        }
        match egg::read_head(&buf) {
            Ok(h) => return Some(h),
            Err(_) if buf.len() == want && want < PROBE_MAX => want = PROBE_MAX,
            Err(_) => return None,
        }
    }
}

/// 분할 세트 볼륨 목록(1번부터 순서대로), 분할이 아니면 None
/// 연 파일이 중간 볼륨이어도 1번부터, 빠진 볼륨 = missing_volume
pub fn resolve(path: &Path) -> Result<Option<Vec<Volume>>, ZipManiaError> {
    let Some(head) = probe(path) else {
        return Ok(None);
    };
    if !head.in_set() {
        return Ok(None);
    }
    let index = DirIndex::scan(path);
    let mut seen: HashSet<u32> = HashSet::new();
    let mut cur = Volume { path: path.to_path_buf(), head };
    seen.insert(head.id);

    // prev 사슬 → 1번 볼륨
    while cur.head.prev != 0 {
        if seen.len() > MAX_VOLUMES {
            return Err(corrupt_chain());
        }
        let prev = index
            .find(cur.head.prev, path)
            .ok_or_else(|| missing(&cur.path, -1))?;
        if !seen.insert(prev.head.id) {
            return Err(corrupt_chain());
        }
        cur = prev;
    }

    // next 사슬 → 끝
    let mut out = vec![cur];
    let mut seen: HashSet<u32> = HashSet::new();
    seen.insert(out[0].head.id);
    while out.last().map(|v| v.head.next).unwrap_or(0) != 0 {
        if out.len() >= MAX_VOLUMES {
            return Err(corrupt_chain());
        }
        let last = out.last().unwrap();
        let next = index
            .find(last.head.next, path)
            .ok_or_else(|| missing(&last.path, 1))?;
        if next.head.prev != last.head.id || !seen.insert(next.head.id) {
            return Err(corrupt_chain());
        }
        out.push(next);
    }
    Ok(Some(out))
}

/// 세트의 1번 볼륨 경로, 분할 아님 또는 세트가 깨짐 = None
pub fn first_volume(path: &Path) -> Option<PathBuf> {
    resolve(path).ok().flatten().map(|v| v[0].path.clone())
}

/// 세트 → 이어 붙인 바이트열, 1번은 통째, 2번부터 머리 제거
pub fn stitch(volumes: &[Volume]) -> Result<Vec<u8>, ZipManiaError> {
    let mut total: u64 = 0;
    for (i, v) in volumes.iter().enumerate() {
        let len = std::fs::metadata(&v.path).map_err(|e| io_err(&v.path, e))?.len();
        let skip = if i == 0 { 0 } else { v.head.len as u64 };
        total += len.saturating_sub(skip);
    }
    let mut out = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
    for (i, v) in volumes.iter().enumerate() {
        let mut f = File::open(&v.path).map_err(|e| io_err(&v.path, e))?;
        if i > 0 {
            f.seek(SeekFrom::Start(v.head.len as u64)).map_err(|e| io_err(&v.path, e))?;
        }
        f.read_to_end(&mut out).map_err(|e| io_err(&v.path, e))?;
    }
    Ok(out)
}

/// 폴더 안 EGG 머리 표, id → 후보 볼륨들
struct DirIndex {
    by_id: HashMap<u32, Vec<Volume>>,
}

impl DirIndex {
    fn scan(path: &Path) -> Self {
        let mut by_id: HashMap<u32, Vec<Volume>> = HashMap::new();
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                let is_egg = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("egg"));
                if !is_egg || !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                if let Some(head) = probe(&p) {
                    if head.in_set() {
                        by_id.entry(head.id).or_default().push(Volume { path: p, head });
                    }
                }
            }
        }
        DirIndex { by_id }
    }

    /// id 의 볼륨, 같은 id 가 여럿이면 연 파일과 세트 이름이 같은 쪽
    fn find(&self, id: u32, opened: &Path) -> Option<Volume> {
        let cands = self.by_id.get(&id)?;
        let want = set_name(opened);
        cands
            .iter()
            .find(|v| want.is_some() && set_name(&v.path) == want)
            .or_else(|| cands.first())
            .cloned()
    }
}

/// name.vol3.egg → (name, 3), 규칙 밖 = None
pub fn split_vol_name(file_name: &str) -> Option<(&str, u32)> {
    let lower = file_name.to_ascii_lowercase();
    let stem_len = lower.strip_suffix(".egg")?.len();
    let stem = &file_name[..stem_len];
    let dot = stem.rfind('.')?;
    let tag = &stem[dot + 1..];
    let num = match tag.get(..3) {
        Some(v) if v.eq_ignore_ascii_case("vol") => &tag[3..],
        _ => return None,
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = num.parse().ok()?;
    (dot > 0).then_some((&stem[..dot], n))
}

/// 세트 이름(name.volN.egg 의 name, 소문자), 규칙 밖 = None
fn set_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    split_vol_name(name).map(|(base, _)| base.to_lowercase())
}

/// 빠진 볼륨 오류, 메시지 끝 = 짐작 이름(규칙 밖이면 이름 없음)
fn missing(neighbor: &Path, step: i64) -> ZipManiaError {
    let name = neighbor
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match split_vol_name(name) {
        Some((base, n)) if n as i64 + step >= 1 => ZipManiaError::new(
            "missing_volume",
            format!("분할 볼륨이 없습니다: {base}.vol{}.egg", n as i64 + step),
        ),
        _ => ZipManiaError::new("missing_volume", "분할 볼륨이 없습니다."),
    }
}

fn corrupt_chain() -> ZipManiaError {
    ZipManiaError::new("corrupt", "분할 볼륨 연결이 잘못되었습니다.")
}

fn io_err(path: &Path, e: std::io::Error) -> ZipManiaError {
    ZipManiaError::new(
        "io_error",
        format!("분할 볼륨을 읽지 못했습니다({}): {e}", path.display()),
    )
}
