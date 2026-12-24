//! 폴더 브라우저의 파일시스템 조회, 드라이브 루트, 하위 폴더(지연), 바로가기, 새 폴더, 탐색기 열기

use std::path::{Path, PathBuf};

use crate::models::{DirNode, QuickAccess};

/// 하위 폴더 목록, None/빈 문자열 = 루트(드라이브)
pub fn list_dir_children(path: Option<&str>) -> Vec<DirNode> {
    match path {
        None | Some("") => dir_roots(),
        Some(p) => read_subdirs(Path::new(p)),
    }
}

/// 알려진 폴더 실경로(리디렉션 반영), SHGetKnownFolderPath 경유, 실패 = None
#[cfg(windows)]
fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        text.map(PathBuf::from)
    }
}

/// 바로가기, 알려진 폴더 + 드라이브 루트, 라벨 번역은 화면이 kind 로, 아이콘은 PNG 바이트
pub fn list_quick_access() -> Vec<QuickAccess> {
    let mut out = Vec::new();

    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
        };
        for (kind, id) in [
            ("desktop", &FOLDERID_Desktop),
            ("downloads", &FOLDERID_Downloads),
            ("documents", &FOLDERID_Documents),
            ("pictures", &FOLDERID_Pictures),
            ("music", &FOLDERID_Music),
        ] {
            let Some(p) = known_folder(id) else { continue };
            if !p.is_dir() {
                continue;
            }
            let path = p.to_string_lossy().into_owned();
            out.push(QuickAccess {
                kind: kind.to_string(),
                name: p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone()),
                icon: crate::sysicon::path_icon_png(&path),
                path,
            });
        }
    }

    #[cfg(not(windows))]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for (kind, sub) in [
            ("desktop", "Desktop"),
            ("downloads", "Downloads"),
            ("documents", "Documents"),
            ("pictures", "Pictures"),
            ("music", "Music"),
        ] {
            let p = home.join(sub);
            if p.is_dir() {
                out.push(QuickAccess {
                    kind: kind.to_string(),
                    name: sub.to_string(),
                    path: p.to_string_lossy().into_owned(),
                    icon: None,
                });
            }
        }
    }

    for d in dir_roots() {
        out.push(QuickAccess {
            kind: "drive".to_string(),
            name: d.name,
            icon: crate::sysicon::path_icon_png(&d.path),
            path: d.path,
        });
    }
    out
}

/// [새 폴더], parent/name 생성 → 경로, 빈 이름, 구분자, 금지 문자, 중복 = 오류(errors.<code> 키)
pub fn create_directory(parent: &str, name: &str) -> Result<String, &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("folderPicker.errEmpty");
    }
    // 구분자, 금지 문자 차단 → 상위 탈출 방지
    if trimmed.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("folderPicker.errChars");
    }
    let dir = Path::new(parent).join(trimmed);
    if dir.exists() {
        return Err("folderPicker.errExists");
    }
    std::fs::create_dir(&dir).map_err(|_| "folderPicker.errCreate")?;
    Ok(dir.to_string_lossy().into_owned())
}

/// 하위 디렉터리 → DirNode(이름 순, 실패, 숨김 제외)
fn read_subdirs(dir: &Path) -> Vec<DirNode> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let meta = match dir_meta(&entry) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_hidden(&name, &meta) {
            continue;
        }
        let path = entry.path();
        out.push(DirNode { has_children: has_subdir(&path), name, path: path.to_string_lossy().into_owned() });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// 항목 메타데이터, macOS = 링크를 따라감(/tmp, /var 가 /private 링크), Windows = 링크 자신 (D3.22)
fn dir_meta(entry: &std::fs::DirEntry) -> std::io::Result<std::fs::Metadata> {
    #[cfg(not(windows))]
    return std::fs::metadata(entry.path());
    #[cfg(windows)]
    entry.metadata()
}

/// 하위 디렉터리 유무(숨김 제외, 첫 항목에서 중단)
fn has_subdir(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(read) => read.flatten().any(|e| match dir_meta(&e) {
            Ok(m) => m.is_dir() && !is_hidden(&e.file_name().to_string_lossy(), &m),
            Err(_) => false,
        }),
        Err(_) => false,
    }
}

/// 숨김 폴더 여부, . 시작 또는 Windows 숨김 속성
fn is_hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        return meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// 파일시스템 루트, Windows = 드라이브 문자(표시 이름은 셸 것)
#[cfg(windows)]
fn dir_roots() -> Vec<DirNode> {
    let mut out = Vec::new();
    for c in b'A'..=b'Z' {
        let root = format!("{}:\\", c as char);
        if std::fs::metadata(&root).is_ok() {
            let name = crate::sysicon::display_name(&root).unwrap_or_else(|| format!("{}:", c as char));
            out.push(DirNode { name, path: root, has_children: true });
        }
    }
    out
}

#[cfg(not(windows))]
fn dir_roots() -> Vec<DirNode> {
    vec![DirNode { name: "/".to_string(), path: "/".to_string(), has_children: true }]
}

/// 탐색기로 폴더 열기
pub fn open_folder(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("\"{path}\""))
            .spawn()
            .map_err(|e| format!("폴더를 열지 못했습니다: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        mac_open(&[path]).map_err(|e| format!("폴더를 열지 못했습니다: {e}"))
    }
}

/// 압축 목록 항목의 메타(크기, 폴더 여부), 폴더 = 재귀 없음 size 0, 없는 경로 = 파일 취급 size 0
pub fn stat_path(path: &str) -> (u64, bool) {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => (0, true),
        Ok(m) => (m.len(), false),
        Err(_) => (0, false),
    }
}

/// 폴더 하위 파일 집계(재귀, 링크 미추적)를 워커에서, 결과는 JobEvent::FolderScanned 로 hwnd 앞에
pub fn scan_folder(hwnd: isize, path: String) {
    std::thread::spawn(move || {
        let (mut count, mut size) = (0usize, 0u64);
        walk_folder(Path::new(&path), &mut count, &mut size);
        crate::jobs::post(hwnd, crate::jobs::JobEvent::FolderScanned { path, count, size });
    });
}

fn walk_folder(dir: &Path, count: &mut usize, size: &mut u64) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_folder(&entry.path(), count, size);
        } else if meta.is_file() {
            *count += 1;
            *size += meta.len();
        }
    }
}

/// 압축 결과 이름의 바탕, 폴더 = 이름 그대로, 파일 = 확장자 하나 제거(셸 확장 ArchiveStem 과 같은 규칙)
pub fn compress_stem(path: &str) -> String {
    let name = path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(i) if i > 0 && !Path::new(path).is_dir() => name[..i].to_string(),
        _ => name.to_string(),
    }
}

/// 각각 압축 출력 경로, <이름>.<ext> 를 각 입력 자리에, 겹치면 이름 (2).ext, 부모 없는 경로는 건너뜀
pub fn plan_each_compress(inputs: &[String], format: &str) -> Vec<crate::models::CompressBatchItem> {
    let ext = match format {
        "7z" => "7z",
        "tar" => "tar",
        _ => "zip",
    };
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for input in inputs {
        let p = PathBuf::from(input);
        let Some(parent) = p.parent().map(|d| d.to_path_buf()) else { continue };
        let stem = compress_stem(input);
        let mut candidate = parent.join(format!("{stem}.{ext}"));
        let mut n = 2;
        while candidate.exists() || taken.contains(&candidate.to_string_lossy().to_lowercase()) {
            candidate = parent.join(format!("{stem} ({n}).{ext}"));
            n += 1;
        }
        taken.insert(candidate.to_string_lossy().to_lowercase());
        out.push(crate::models::CompressBatchItem { input: input.clone(), output: candidate.to_string_lossy().to_string() });
    }
    out
}

/// 파일을 기본 연결 프로그램으로 열기, owner = UAC 와 연결 선택 창의 부모, 워커 스레드에서 부른다
/// explorer 경유 금지, 실행된 창이 앞으로 못 나온다(D3.28)
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn run_default(path: &Path, owner: isize) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};

        let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let file = wide(path);
        let dir = path.parent().map(wide);
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            hwnd: HWND(owner as *mut core::ffi::c_void),
            lpFile: PCWSTR(file.as_ptr()),
            lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let r = ShellExecuteExW(&mut sei);
        if com {
            CoUninitialize();
        }
        match r {
            Ok(()) => Ok(()),
            // UAC [아니요] = 사용자 선택, 오류 아님
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
            Err(e) => Err(format!("파일을 실행하지 못했습니다: {e}")),
        }
    }
    #[cfg(not(windows))]
    {
        mac_open(&[&path.to_string_lossy()]).map_err(|e| format!("파일을 실행하지 못했습니다: {e}"))
    }
}

/// 탐색기에서 파일 선택 상태로 열기(explorer /select), [원본 파일] 용
pub fn reveal_file(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map_err(|e| format!("파일 위치를 열지 못했습니다: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        mac_open(&["-R", path]).map_err(|e| format!("파일 위치를 열지 못했습니다: {e}"))
    }
}

/// macOS open 명령(Finder, 기본 앱), 종료 코드까지 확인
#[cfg(not(windows))]
fn mac_open(args: &[&str]) -> Result<(), String> {
    let st = std::process::Command::new("/usr/bin/open").args(args).status().map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err(st.to_string()) }
}

/// Windows 기본 앱 설정(ms-settings:defaultapps), 선택 창의 폴백
pub fn open_default_apps() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg("ms-settings:defaultapps")
            .creation_flags(0x0800_0000)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("미지원".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 함께 고른 것끼리도 이름이 겹치지 않는다, 겹치면 뒤 결과가 앞 결과를 덮음
    #[test]
    fn 각각_압축의_이름() {
        let d = std::env::temp_dir().join(format!("zipmania_each_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for n in ["11.22", "11.33"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        for n in ["a.txt", "a.doc"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let inputs: Vec<String> =
            ["11.22", "11.33", "a.txt", "a.doc"].iter().map(|n| d.join(n).to_string_lossy().to_string()).collect();
        let items = plan_each_compress(&inputs, "zip");
        let _ = std::fs::remove_dir_all(&d);
        let got: Vec<String> =
            items.iter().map(|i| Path::new(&i.output).file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(got, ["11.22.zip", "11.33.zip", "a.zip", "a (2).zip"]);
    }
}
