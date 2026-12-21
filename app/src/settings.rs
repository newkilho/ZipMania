//! 설정 TOML 로드, 저장(exe 옆 ZipMania.toml), 테마, 언어, 해제 기본값, 최근 파일
//! 없음과 판독 실패를 구분해 통지(load_at_checked)


use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 앱 설정, window_width/window_height 의 0 = 미지정, double_click = open/extract
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub language: String,
    pub double_click: String,
    pub extract_create_subfolder: bool,
    pub extract_delete_after: bool,
    pub extract_auto_close: bool,
    pub extract_open_folder: bool,
    pub compress_auto_close: bool,
    pub compress_open_folder: bool,
    pub low_priority: bool,
    pub shell_integration: bool,
    pub shell_menu_cascade: bool,
    pub file_assoc: Vec<String>,
    pub file_assoc_initialized: bool,
    pub assoc_banner_dismissed: bool,
    pub recent_files: Vec<String>,
    pub window_width: u32,
    pub window_height: u32,
    pub window_maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            language: "system".into(),
            double_click: "open".into(),
            extract_create_subfolder: true,
            extract_delete_after: false,
            extract_auto_close: false,
            extract_open_folder: false,
            compress_auto_close: false,
            compress_open_folder: false,
            low_priority: false,
            shell_integration: false,
            shell_menu_cascade: false,
            file_assoc: Vec::new(),
            file_assoc_initialized: false,
            assoc_banner_dismissed: false,
            recent_files: Vec::new(),
            window_width: 0,
            window_height: 0,
            window_maximized: false,
        }
    }
}

/// 설정 파일 이름, 셸 확장 C++ 도 같은 이름 — 아래 테스트가 대조
const FILE_NAME: &str = "ZipMania.toml";
/// 1.1.1 까지의 이름
const OLD_FILE_NAME: &str = "settings.toml";

/// 설정 폴더, macOS = ~/Library/Application Support/ZipMania(번들 안은 서명이 깨짐) (D3.22)
#[cfg(target_os = "macos")]
fn settings_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or_else(|| "HOME 이 없습니다".to_string())?;
    let dir = PathBuf::from(home).join("Library").join("Application Support").join("ZipMania");
    std::fs::create_dir_all(&dir).map_err(|e| format!("설정 폴더를 만들지 못했습니다({}): {e}", dir.display()))?;
    Ok(dir)
}

/// 설정 폴더 = exe 옆(%APPDATA% 아님)
#[cfg(not(target_os = "macos"))]
fn settings_dir() -> Result<PathBuf, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("실행 파일 경로를 찾지 못했습니다: {e}"))?;
    let dir = exe.parent().ok_or_else(|| "실행 파일 폴더를 찾지 못했습니다".to_string())?;
    Ok(dir.to_path_buf())
}

/// 설정 파일 경로
fn settings_file() -> Result<PathBuf, String> {
    Ok(migrate(&settings_dir()?))
}

/// 옛 settings.toml → ZipMania.toml 이름 바꾸기(새 파일이 없을 때만), 옮기지 못하면 옛 파일 경로
fn migrate(dir: &std::path::Path) -> PathBuf {
    let path = dir.join(FILE_NAME);
    let old = dir.join(OLD_FILE_NAME);
    if !path.exists() && old.exists() && fs::rename(&old, &path).is_err() {
        return old;
    }
    path
}

/// 설정 파일 경로(설치/제거 훅 포함 모든 호출부)
pub fn settings_path_headless() -> Result<PathBuf, String> {
    settings_file()
}

/// 설정 읽기, 없거나 파싱 실패 = 기본값
pub fn load() -> Settings {
    load_checked().0
}

/// 값 + 믿어도 되는지(load_at_checked 참조)
pub fn load_checked() -> (Settings, bool) {
    match settings_file() {
        Ok(p) => load_at_checked(&p),
        Err(_) => (Settings::default(), true),
    }
}

/// 경로 지정 읽기
#[cfg(test)]
pub fn load_at(path: &std::path::Path) -> Settings {
    load_at_checked(path).0
}

/// 값 + 신뢰 여부, false = 파일은 있는데 읽지 못함 → 그 기본값으로 동기화 금지, 없는 파일만 true
pub fn load_at_checked(path: &std::path::Path) -> (Settings, bool) {
    match fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Settings>(&text) {
            Ok(mut s) => {
                // 옛 9개 언어판의 중국어 = 간체
                if s.language == "zh" {
                    s.language = "zh-Hans".into();
                }
                (s, true)
            }
            Err(_) => (Settings::default(), false),
        },
        // 없음만 신뢰, 권한 오류와 잠김은 첫 실행 아님
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), true),
        Err(_) => (Settings::default(), false),
    }
}

/// 설정 저장
pub fn save(settings: &Settings) -> Result<(), String> {
    save_at(&settings_file()?, settings)
}

/// 경로 지정 저장, 같은 폴더 임시 파일 → rename, fs::write 금지(자른 뒤 기록)
pub fn save_at(path: &std::path::Path, settings: &Settings) -> Result<(), String> {
    let text = toml::to_string_pretty(settings).map_err(|e| format!("설정 직렬화 실패: {e}"))?;

    // 임시 파일은 같은 폴더 필수 — rename 은 볼륨 초과 불가
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text).map_err(|e| format!("설정 저장 실패: {e}"))?;
    // Windows 의 rename = 기존 파일 덮어쓰기, 실패 시 임시 파일 정리 + 원본 유지
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("설정 저장 실패: {e}")
    })
}

#[cfg(test)]
mod tests {
    /// 깨진 설정 파일은 "기본값"이 아니라 "모른다"다(없는 파일과 읽지 못한 파일의 구분)
    #[test]
    fn 깨진_설정은_믿을_수_없다고_알린다() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("zipmania_settings_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("settings.toml");

        // 없는 파일 = 기본값이 정답
        let _ = std::fs::remove_file(&path);
        assert!(super::load_at_checked(&path).1, "없는 파일을 못 믿는다고 했다");

        // 정상 파일: 믿는다
        std::fs::write(&path, "language = \"ko\"\n").unwrap();
        assert!(super::load_at_checked(&path).1, "정상 파일을 못 믿는다고 했다");

        // 잘린 파일 = 신뢰 금지
        std::fs::write(&path, "language = \"ko\"\nfile_assoc = [\"zi").unwrap();
        let (s, trusted) = super::load_at_checked(&path);
        assert!(!trusted, "깨진 설정을 믿는다고 했다 — 파일 연결이 통째로 해제된다");
        assert!(s.file_assoc.is_empty(), "깨진 설정에서 값을 건져 올렸다");

        // 읽지 못한 경우(권한, 잠김)도 "없음"이 아니다 — 폴더를 파일 자리에 두어 흉내 낸다
        let blocked = dir.join("blocked.toml");
        std::fs::create_dir_all(&blocked).unwrap();
        assert!(
            !super::load_at_checked(&blocked).1,
            "읽지 못한 설정을 첫 실행으로 취급했다"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 셸 확장(C++)도 같은 규칙으로 설정 파일 탐색 — 실행 파일 옆의 ZipMania.toml
    #[test]
    fn 셸확장도_실행파일_옆_설정을_읽는다() {
        let src = include_str!("../../shellext/ZipManiaShell.cpp");
        assert!(
            src.contains(&format!(r#"ParentDir(ExePath()) + L"\\{}""#, super::FILE_NAME)),
            "ZipManiaShell.cpp 가 실행 파일 옆의 {} 을 읽지 않는다",
            super::FILE_NAME
        );
        assert!(!src.contains(super::OLD_FILE_NAME), "ZipManiaShell.cpp 에 옛 설정 이름이 남아 있다");
        assert!(
            !src.contains("RoamingAppData"),
            "ZipManiaShell.cpp 에 옛 %APPDATA% 경로가 남아 있다"
        );
    }

    /// 저장 = 임시 파일 → rename, .tmp 미잔존 + 내용 온전 필요
    #[test]
    fn 저장은_임시파일을_남기지_않는다() {
        let dir = std::env::temp_dir().join(format!("zipmania_set_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");

        let mut s = super::Settings::default();
        s.language = "ko".into();
        s.file_assoc = vec!["zip".into(), "7z".into()];
        super::save_at(&path, &s).expect("저장 실패");

        assert!(path.is_file(), "설정 파일이 없다");
        assert!(!dir.join("settings.toml.tmp").exists(), "임시 파일이 남았다");
        let back = super::load_at(&path);
        assert_eq!(back.language, "ko");
        assert_eq!(back.file_assoc, vec!["zip".to_string(), "7z".to_string()]);

        // 덮어쓰기도 같은 경로(기존 파일 존재 시에도 rename 이 대체)
        s.language = "en".into();
        super::save_at(&path, &s).expect("덮어쓰기 실패");
        assert_eq!(super::load_at(&path).language, "en");
        assert!(!dir.join("settings.toml.tmp").exists(), "임시 파일이 남았다");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 옛 설정값 zh → zh-Hans, 언어 목록에서 선택이 비지 않게
    #[test]
    fn 옛_중국어_설정은_간체로_읽는다() {
        let dir = std::env::temp_dir().join(format!("zipmania_set_zh_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        std::fs::write(&path, "language = \"zh\"\n").unwrap();
        assert_eq!(super::load_at(&path).language, "zh-Hans");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 옛 settings.toml 은 새 이름으로 옮기고, 새 파일이 있으면 건드리지 않는다
    #[test]
    fn 옛_설정_파일을_새_이름으로_옮긴다() {
        let dir = std::env::temp_dir().join(format!("zipmania_migrate_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join(super::OLD_FILE_NAME);
        let new = dir.join(super::FILE_NAME);

        assert_eq!(super::migrate(&dir), new, "둘 다 없으면 새 이름");
        std::fs::write(&old, "language = \"ko\"\n").unwrap();
        assert_eq!(super::migrate(&dir), new);
        assert!(!old.exists(), "옛 파일이 남았다");
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "language = \"ko\"\n");

        std::fs::write(&old, "language = \"en\"\n").unwrap();
        assert_eq!(super::migrate(&dir), new);
        assert!(old.exists(), "새 파일이 있는데 옛 파일을 옮겼다");
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "language = \"ko\"\n", "새 파일을 덮었다");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
