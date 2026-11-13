//! 설치 루트와 셸 확장 DLL 위치, dev = app/binaries, 배포 = exe 옆

use std::path::PathBuf;

/// 설치 루트(7z.dll, shell/ 이 있는 폴더), 스파스 패키지의 외부 위치
pub fn install_root() -> PathBuf {
    #[cfg(debug_assertions)]
    {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries")
    }
    #[cfg(not(debug_assertions))]
    {
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(PathBuf::from))
            .unwrap_or_default()
    }
}

/// ZipManiaShell.dll 절대경로, 설치 루트의 shell/x64
pub fn shellext_dll_path() -> String {
    install_root()
        .join(crate::shell_reg::SHELLEXT_DIR)
        .join(crate::shell_reg::SHELLEXT_DLL)
        .to_string_lossy()
        .to_string()
}

/// 번들 7z 엔진 파일 이름
#[cfg(not(target_os = "macos"))]
const SEVENZIP_FILE: &str = "7z.dll";
#[cfg(target_os = "macos")]
const SEVENZIP_FILE: &str = "7z.so";

/// 번들 7z.dll, dev = app/binaries, 배포 = exe 옆 평면 배치, macOS 배포 = 번들 Contents/Frameworks (D3.22)
pub fn sevenzip_dll_file() -> Result<PathBuf, zipmania_archive::SevenZipError> {
    #[cfg(debug_assertions)]
    {
        Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries").join(SEVENZIP_FILE))
    }
    #[cfg(all(not(debug_assertions), target_os = "macos"))]
    {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().and_then(|p| p.parent()).map(|p| p.join("Frameworks")))
            .ok_or_else(|| zipmania_archive::SevenZipError::Resource("실행 파일 폴더를 찾지 못했습니다".to_string()))?;
        Ok(dir.join(SEVENZIP_FILE))
    }
    #[cfg(all(not(debug_assertions), not(target_os = "macos")))]
    {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
            .ok_or_else(|| zipmania_archive::SevenZipError::Resource("실행 파일 폴더를 찾지 못했습니다".to_string()))?;
        Ok(dir.join(SEVENZIP_FILE))
    }
}

/// 원본 삭제(파일, 폴더 통째), 콘솔 -delsrc 와 압축 창 [압축 후 원본 삭제] 공용, 반환 = 경로마다 결과
pub fn remove_paths(paths: &[String]) -> Vec<(String, std::io::Result<()>)> {
    paths
        .iter()
        .map(|p| {
            let path = std::path::Path::new(p);
            let r = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            (p.clone(), r)
        })
        .collect()
}
