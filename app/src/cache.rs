//! 세션 임시 루트(%TEMP%\Ara_<랜덤>)와 아카이브별 캐시 경로, 항목 열기/드래그가 같은 자리를 쓴다
//! 내부 경로 → 실제 경로는 inner_dest_path 한 곳(sanitize + resolve_under + verbatim 제거) (D3.14, D3.15)

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// 프로세스 시작 뒤 첫 사용 때 생성, 종료 시 cleanup 이 통째로 지운다
static TEMP_ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("Ara_{:016x}", random_u64()));
    let _ = std::fs::create_dir_all(&dir);
    dir
});

/// 난수 u64, RandomState 시드(외부 crate 없음), 충돌 방지용이지 보안 근거 아님
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// 세션 임시 루트
pub fn temp_root() -> &'static Path {
    &TEMP_ROOT
}

/// 종료 시 임시 루트 통째 삭제(만든 적 없으면 아무것도 안 함), 실패 무시
pub fn cleanup() {
    if let Some(root) = LazyLock::get(&TEMP_ROOT) {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// 아카이브 경로 → 임시 폴더명(금지 문자, 끝 공백, 마침표 정리)
pub fn archive_folder_name(archive: &str) -> String {
    let base = archive.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(archive);
    let name: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let trimmed = name.trim_end_matches([' ', '.']);
    if trimmed.is_empty() { "archive".to_string() } else { trimmed.to_string() }
}

/// 아카이브 절대 경로 해시, 64비트 그대로(잘라 쓰면 충돌해 엉뚱한 파일을 연다)
pub fn archive_hash(archive: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    archive.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// 아카이브 전용 캐시 폴더(Ara_<랜덤>/<해시>/<압축 파일명>), 폴더 생성은 호출측
/// 해시 = 경로 + 크기 + 수정 시각, 바뀐 아카이브(편집, 외부 변경) = 새 폴더, 옛 폴더는 종료 정리까지 그대로 (D3.14)
pub fn archive_temp_dir(archive: &str) -> PathBuf {
    temp_root().join(archive_hash(&source_key(archive))).join(archive_folder_name(archive))
}

/// 캐시 키 원문, 메타데이터를 못 읽으면 경로만
fn source_key(archive: &str) -> String {
    let Ok(m) = std::fs::metadata(archive) else {
        return archive.to_string();
    };
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{archive}
{}
{mtime}", m.len())
}

/// 내부 경로 → 안전한 상대 경로, 안전하지 않으면 None, 자체 구현 금지
pub fn inner_rel_path(inner: &str) -> Option<PathBuf> {
    zipmania_archive::paths::sanitize(inner).ok()
}

/// \\?\ 접두사 제거, \\?\UNC\서버\공유 = \\서버\공유, 셸은 verbatim 경로를 파싱하지 못한다(D3.15)
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    use std::path::{Component, Prefix};
    let mut comps = p.components();
    let Some(Component::Prefix(pre)) = comps.next() else {
        return p;
    };
    let head = match pre.kind() {
        Prefix::VerbatimDisk(d) => format!(r"{}:\", d as char),
        Prefix::VerbatimUNC(server, share) => {
            format!(r"\\{}\{}\", server.to_string_lossy(), share.to_string_lossy())
        }
        _ => return p,
    };
    let mut out = PathBuf::from(head);
    for c in comps {
        if matches!(c, Component::RootDir) {
            continue;
        }
        out.push(c.as_os_str());
    }
    out
}

/// 내부 경로 → base 하위 실제 출력 경로, sanitize + resolve_under, 루트 자신이 링크면 거부
/// 항목 열기, 드래그, CF_HDROP 공용 진입점, 분기 금지(D3.14)
pub fn inner_dest_path(base: &Path, inner: &str) -> Option<PathBuf> {
    if std::fs::symlink_metadata(base).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return None;
    }
    let rel = inner_rel_path(inner)?;
    zipmania_archive::paths::resolve_under(base, &rel).ok().map(strip_verbatim)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 임시 캐시 폴더 이름 = 경로 전체 구분
    #[test]
    fn 캐시_해시는_경로를_구분한다() {
        let a = archive_hash(r"C:\A\같은이름.zip");
        let b = archive_hash(r"C:\B\같은이름.zip");
        assert_ne!(a, b, "다른 폴더의 같은 이름이 같은 해시가 되었다");
        assert_eq!(a.len(), 16, "해시를 잘라 쓰고 있다: {a}");
        assert_eq!(a, archive_hash(r"C:\A\같은이름.zip"), "같은 경로인데 해시가 다르다");
    }

    /// 같은 경로라도 내용이 바뀐 아카이브는 다른 캐시 폴더, 옛 캐시의 낡은 파일을 열지 않게
    #[test]
    fn 바뀐_아카이브는_새_캐시_폴더() {
        let dir = std::env::temp_dir().join(format!("zm_cache_key_{:016x}", random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.zip");
        std::fs::write(&f, b"one").unwrap();
        let p = f.to_string_lossy().to_string();
        let first = archive_temp_dir(&p);
        assert_eq!(first, archive_temp_dir(&p), "그대로인 아카이브인데 폴더가 바뀌었다");
        std::fs::write(&f, b"two two").unwrap();
        assert_ne!(first, archive_temp_dir(&p), "편집된 아카이브가 옛 캐시 폴더를 쓴다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn s(inner: &str) -> Option<String> {
        inner_rel_path(inner).map(|p| p.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn 폴더_구조는_유지한다() {
        assert_eq!(s("사진/2026/겨울.png").as_deref(), Some("사진/2026/겨울.png"));
        assert_eq!(s("a\\b\\c.txt").as_deref(), Some("a/b/c.txt"));
    }

    #[test]
    fn 상위_탈출은_거부한다() {
        assert_eq!(s("../탈출.txt"), None);
        assert_eq!(s("a/../../탈출.txt"), None);
        assert_eq!(s(".."), None);
    }

    /// 드라이브 접두사 push 금지, 결합 결과가 임시 루트 안인지 확인
    #[test]
    fn 드라이브_접두사는_상대화한다() {
        let base = Path::new(r"C:\Temp\Ara_x\hash\arc.zip");
        for evil in [r"C:\Windows\notepad.exe", "C:/Windows/notepad.exe", "/Windows/notepad.exe"] {
            let rel = inner_rel_path(evil).expect("상대화되어야 한다");
            assert!(rel.is_relative(), "{evil} → 상대경로가 아니다: {rel:?}");
            let joined: PathBuf = base.join(&rel);
            assert!(joined.starts_with(base), "{evil} → 임시 루트를 벗어났다: {joined:?}");
        }
    }

    fn make_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// 조상에 낀 링크 거부
    #[cfg(windows)]
    #[test]
    fn 조상에_낀_링크는_거부한다() {
        let root = std::env::temp_dir().join(format!("zm_junc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let base = root.join("base");
        let outside = root.join("outside");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("victim.txt"), "원본").unwrap();
        assert!(make_junction(&base.join("link"), &outside), "정션을 만들지 못했다(테스트 전제가 깨졌다)");

        assert!(inner_rel_path("link/victim.txt").is_some(), "sanitize 는 통과해야 이 테스트가 의미가 있다");
        assert!(inner_dest_path(&base, "link/victim.txt").is_none(), "임시 루트 밖을 가리키는 경로를 내줬다");
        let good = inner_dest_path(&base, "sub/ok.txt").expect("정상 경로를 거부했다");
        let root_abs = base.canonicalize().map(strip_verbatim).unwrap_or_else(|_| base.clone());
        assert!(good.starts_with(&root_abs), "정상 경로가 루트 밖이다: {good:?}");
        assert_eq!(std::fs::read_to_string(outside.join("victim.txt")).unwrap(), "원본", "검사만 했는데 대상이 바뀌었다");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 루트 자신이 링크여도 거부
    #[cfg(windows)]
    #[test]
    fn 루트_자신이_링크여도_거부한다() {
        let root = std::env::temp_dir().join(format!("zm_junc_root_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("victim.txt"), "원본").unwrap();
        let base = root.join("base");
        assert!(make_junction(&base, &outside), "정션을 만들지 못했다(테스트 전제가 깨졌다)");
        assert!(inner_dest_path(&base, "victim.txt").is_none(), "루트가 정션인데 경로를 내줬다");
        assert_eq!(std::fs::read_to_string(outside.join("victim.txt")).unwrap(), "원본");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 실재하는 루트는 canonicalize 로 \\?\ 접두사가 붙는다, 셸에 넘기기 전에 뗀다
    #[cfg(windows)]
    #[test]
    fn 셸에_넘길_경로에_verbatim_접두사가_없다() {
        let base = std::env::temp_dir().join(format!("zm_verb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        let got = inner_dest_path(&base, "sub/문서.txt").expect("정상 경로를 거부했다");
        let s = got.to_string_lossy();
        assert!(!s.starts_with(r"\\?\"), "탐색기가 파싱하지 못하는 경로를 내줬다: {s}");
        assert!(s.ends_with(r"sub\문서.txt"), "경로가 어긋났다: {s}");
        std::fs::write(&got, "내용").unwrap();
        assert_eq!(std::fs::read_to_string(base.join("sub").join("문서.txt")).unwrap(), "내용");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 폴더_이름_정리() {
        assert_eq!(archive_folder_name(r"C:\a\b:c?.zip "), "b_c_.zip");
        assert_eq!(archive_folder_name("..."), "archive");
    }
}
