//! 파일 연결 등록, 앱이 HKCU 에 직접 기록(인스톨러 아님)
//! 등록 = .<ext> 기본값 + OpenWithProgids, 원래 값은 Software\ZipMania\FileAssoc 에 백업
//! (F) (D4)


/// 연결 대상 확장자 정본, 환경설정 목록(screens/settings.rs 가 직접 읽음) + 설치 시 기본값
/// READ_EXTS 와 다른 목록
pub const DEFAULT_ASSOC_EXTS: &[&str] =
    &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "egg", "alz"];

#[cfg(windows)]
/// 확장자 → ProgID(ZipMania.zip)
fn prog_id(ext: &str) -> String {
    format!("ZipMania.{ext}")
}

/// 확장자 상태
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssocStatus {
    pub ext: String,
    pub registered: bool,
    pub ours: bool,
    pub other: Option<String>,
    pub hard: bool,
    pub broken: bool,
    /// 지정이 버려졌거나 후보가 여럿이라 Windows 가 앱을 묻는다(FILEASSOC.md 12.1)
    pub stale: bool,
}

#[cfg(windows)]
/// 탐색기 유형 열 이름, 등록 시점 언어로 고정, 모르는 언어는 영어
fn type_name(ext: &str, lang: &str) -> String {
    zipmania_i18n::text("assoc.typeName", lang).replace("{ext}", &ext.to_uppercase())
}

#[cfg(windows)]
/// [기본 앱 선택] 창(IAssocHandler::GetUIName)이 보는 앱 이름, 등록 시점 언어로 고정(F)
fn app_name(lang: &str) -> String {
    zipmania_i18n::text("app.name", lang).into()
}

// ── Windows 구현 ─────────────────────────────────────────────────────────────

#[cfg(windows)]
mod imp {
    use super::{app_name, prog_id, type_name};
    use std::io;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;

    /// 백업 키, 값 이름 = 확장자, 값 = 원래 ProgID
    const BACKUP_KEY: &str = r"Software\ZipMania\FileAssoc";

    fn exe_path() -> io::Result<String> {
        Ok(std::env::current_exe()?.to_string_lossy().to_string())
    }

    /// 앱 이름 기록 위치, exe 하나에 한 번 = 모든 확장자 적용
    /// <ProgID>\FriendlyAppName 은 먹지 않는다(F)
    fn app_name_key() -> io::Result<String> {
        let exe = std::env::current_exe()?;
        let file = exe
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok(format!(r"Software\Classes\Applications\{file}"))
    }

    /// 앱 이름 등록
    pub fn set_app_name(lang: &str) -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (k, _) = hkcu.create_subkey(app_name_key()?)?;
        k.set_value("FriendlyAppName", &app_name(lang))?;
        Ok(())
    }

    /// 앱 이름 등록 제거, 우리 값만 지우고 키가 비면 키도 제거
    pub fn clear_app_name() {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(key) = app_name_key() else { return };
        if let Ok(k) = hkcu.open_subkey_with_flags(&key, winreg::enums::KEY_ALL_ACCESS) {
            let _ = k.delete_value("FriendlyAppName");
            if k.enum_values().next().is_none() && k.enum_keys().next().is_none() {
                drop(k);
                let _ = hkcu.delete_subkey(&key);
            }
        }
    }

    /// 우리가 잡고 있는 확장자 목록(백업 키 기준)
    pub fn registered_exts() -> Vec<String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        match hkcu.open_subkey_with_flags(BACKUP_KEY, KEY_READ) {
            Ok(k) => k.enum_values().filter_map(|v| v.ok()).map(|(n, _)| n).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 확장자 1개 연결
    pub fn register(ext: &str, lang: &str) -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let exe = exe_path()?;
        let pid = prog_id(ext);

        // 1) ProgID — 표시 이름, 아이콘, 실행 명령
        let (k, _) = hkcu.create_subkey(format!(r"Software\Classes\{pid}"))?;
        k.set_value("", &type_name(ext, lang))?;

        // 아이콘 = exe 에 박힌 확장자별 리소스, 전용 아이콘 없으면 기본, assoc_icon 참조
        let (icon, _) = hkcu.create_subkey(format!(r"Software\Classes\{pid}\DefaultIcon"))?;
        icon.set_value("", &crate::assoc_icon::icon_ref(&exe, ext))?;

        // --launch = 설정에 따라 열기/풀기(cli.rs Verb::Launch), 우클릭 [열기]의 --open 과 별개 (D3.41)
        let (cmd, _) =
            hkcu.create_subkey(format!(r"Software\Classes\{pid}\shell\open\command"))?;
        cmd.set_value("", &format!("\"{exe}\" --launch \"%1\""))?;

        // 2) 확장자 키 — 기본값을 우리 것으로, 원래 값은 되돌리기용으로 적어 둔다
        let ext_key = format!(r"Software\Classes\.{ext}");
        let previous = hkcu
            .open_subkey_with_flags(&ext_key, KEY_READ)
            .ok()
            .and_then(|k| k.get_value::<String, _>("").ok())
            .unwrap_or_default();

        // 빈 문자열 = 원래 HKCU 에 값 없음, 이미 우리 것이면 백업 덮어쓰기 금지
        if previous != pid {
            let (b, _) = hkcu.create_subkey(BACKUP_KEY)?;
            b.set_value(ext, &previous)?;
        }

        let (e, _) = hkcu.create_subkey(&ext_key)?;
        e.set_value("", &pid)?;

        // 3) 연결 프로그램 후보 등록, UserChoice 차단 시에도 목록에는 노출
        let (ow, _) = hkcu.create_subkey(format!(r"{ext_key}\OpenWithProgids"))?;
        ow.set_value(&pid, &"")?;

        Ok(())
    }

    /// 기본 앱 지정이 우리를 가리킬 때만 제거, 실패는 무시 — 화면이 broken 으로 포착
    fn clear_user_choice(ext: &str, pid: &str) {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let base = format!(r"{FILE_EXTS}\.{ext}");

        let points_to_us = |path: &str| -> bool {
            hkcu.open_subkey_with_flags(path, KEY_READ)
                .ok()
                .and_then(|k| k.get_value::<String, _>("ProgId").ok())
                .map(|v| v.eq_ignore_ascii_case(pid))
                .unwrap_or(false)
        };

        // Win11 은 ProgId 가 하위 키, 하나라도 우리를 가리키면 키째 제거
        if points_to_us(&format!(r"{base}\UserChoiceLatest\ProgId"))
            || points_to_us(&format!(r"{base}\UserChoiceLatest"))
        {
            let _ = hkcu.delete_subkey_all(format!(r"{base}\UserChoiceLatest"));
        }
        if points_to_us(&format!(r"{base}\UserChoice")) {
            let _ = hkcu.delete_subkey_all(format!(r"{base}\UserChoice"));
        }
    }

    /// 확장자 1개 연결 해제 + 원래 프로그램 복원
    pub fn unregister(ext: &str) -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let pid = prog_id(ext);
        let ext_key = format!(r"Software\Classes\.{ext}");

        // ProgID 삭제 전에 기본 앱 지정 해제, 순서 지킬 것
        clear_user_choice(ext, &pid);

        let backup = hkcu.open_subkey_with_flags(BACKUP_KEY, KEY_READ).ok();
        let previous: String = backup
            .as_ref()
            .and_then(|k| k.get_value(ext).ok())
            .unwrap_or_default();

        if let Ok(k) = hkcu.open_subkey_with_flags(&ext_key, winreg::enums::KEY_ALL_ACCESS) {
                    // 기본값이 우리 것일 때만 손댄다
            let current: String = k.get_value("").unwrap_or_default();
            if current == pid {
                if previous.is_empty() {
                    // 원래 값 없었음 → 삭제, 빈 문자열은 앱을 선택하세요를 부른다
                    let _ = k.delete_value("");
                } else {
                    let _ = k.set_value("", &previous);
                }
            }
            if let Ok(ow) =
                k.open_subkey_with_flags("OpenWithProgids", winreg::enums::KEY_ALL_ACCESS)
            {
                let _ = ow.delete_value(&pid);
                // 우리만 있던 목록이면 빈 키를 남기지 않는다
                if ow.enum_values().next().is_none() {
                    drop(ow);
                    let _ = k.delete_subkey("OpenWithProgids");
                }
            }
        }

        // 확장자 키가 완전히 비면 통째로 제거, 빈 껍데기는 다른 프로그램 판정에 간섭
        if let Ok(k) = hkcu.open_subkey_with_flags(&ext_key, KEY_READ) {
            if k.enum_values().next().is_none() && k.enum_keys().next().is_none() {
                drop(k);
                let _ = hkcu.delete_subkey(&ext_key);
            }
        }

        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{pid}"));
        if let Ok(b) = hkcu.open_subkey_with_flags(BACKUP_KEY, winreg::enums::KEY_ALL_ACCESS) {
            let _ = b.delete_value(ext);
        }
        Ok(())
    }

    /// 탐색기 기본 앱이 기록되는 곳
    const FILE_EXTS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";

    /// 기본 앱 지정 하나, Windows 가 쓰는 것(Honored) / 버린 것(Stale)
    enum Choice {
        Honored(String),
        Stale(String),
    }

    /// 사용자가 고른 기본 앱, 자리 = UserChoiceLatest(ProgId 가 하위 키) + 옛 UserChoice
    /// 나중에 쓴 키가 이긴다, 같은 시각이면 Latest, 확장자에 등록 안 된 ProgID 는 Windows 가 버린다
    /// 실측 Win11 26300(2026-11-22): Latest 는 11-16 에 일괄 기록, 선택 창은 옛 키에만 쓰고 셸은 옛 키를 따름
    /// 사진 앱의 옛 AppX43… 처럼 빠진 ProgID 둘뿐이면 앱 선택, (FILEASSOC.md 12.1)
    fn user_choice(ext: &str) -> Option<Choice> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let base = format!(r"{FILE_EXTS}\.{ext}");
        // (ProgID, 키 기록 시각)
        let read = |path: String| -> Option<(String, u64)> {
            let k = hkcu.open_subkey_with_flags(path, KEY_READ).ok()?;
            let v = k.get_value::<String, _>("ProgId").ok()?.trim().to_string();
            let ft = k
                .query_info()
                .map(|i| {
                    let t = &*i.last_write_time;
                    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
                })
                .unwrap_or(0);
            (!v.is_empty()).then_some((v, ft))
        };
        let latest = read(format!(r"{base}\UserChoiceLatest\ProgId"))
            // 변형 대비: UserChoiceLatest 자체에 값이 있는 경우
            .or_else(|| read(format!(r"{base}\UserChoiceLatest")));
        let mut found: Vec<(String, u64)> =
            latest.into_iter().chain(read(format!(r"{base}\UserChoice"))).collect();
        // 나중 것이 앞, 같으면 Latest(정렬 안정)
        found.sort_by_key(|f| std::cmp::Reverse(f.1));
        let mut stale = None;
        for (v, _) in found {
            if honored(ext, &v) {
                return Some(Choice::Honored(v));
            }
            stale.get_or_insert(v);
        }
        stale.map(Choice::Stale)
    }

    /// Windows 가 받아 주는 지정인가 = ProgID 키가 있고 HKCR\.ext\OpenWithProgids 나 클래스 기본값에 있음
    /// Applications\<exe>(찾아보기로 고른 것)는 목록에 안 오르므로 키만 있으면 된다
    fn honored(ext: &str, pid: &str) -> bool {
        let hkcr = RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT);
        if hkcr.open_subkey_with_flags(pid, KEY_READ).is_err() {
            return false;
        }
        if pid.to_ascii_lowercase().starts_with(r"applications\") {
            return true;
        }
        class_progid(ext).eq_ignore_ascii_case(pid)
            || hkcr
                .open_subkey_with_flags(format!(r".{ext}\OpenWithProgids"), KEY_READ)
                .map(|k| {
                    k.enum_values()
                        .filter_map(|v| v.ok())
                        .any(|(name, _)| name.eq_ignore_ascii_case(pid))
                })
                .unwrap_or(false)
    }

    /// 이 확장자를 맡겠다는(OpenWithProgids, HKCR) 실재 ProgID 수, 둘 이상 + 지정·이력 없음 = Windows 가 묻는다
    fn open_with_candidates(ext: &str) -> usize {
        let hkcr = RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT);
        hkcr.open_subkey_with_flags(format!(r".{ext}\OpenWithProgids"), KEY_READ)
            .map(|k| {
                k.enum_values()
                    .filter_map(|v| v.ok())
                    .filter(|(name, _)| {
                        !name.is_empty() && hkcr.open_subkey_with_flags(name, KEY_READ).is_ok()
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    /// 확장자 클래스 연결, HKCU → HKCR 순
    fn class_progid(ext: &str) -> String {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(k) = hkcu.open_subkey_with_flags(format!(r"Software\Classes\.{ext}"), KEY_READ) {
            if let Ok(v) = k.get_value::<String, _>("") {
                if !v.trim().is_empty() {
                    return v.trim().to_string();
                }
            }
        }
        RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT)
            .open_subkey_with_flags(format!(".{ext}"), KEY_READ)
            .and_then(|k| k.get_value::<String, _>(""))
            .map(|v| v.trim().to_string())
            .unwrap_or_default()
    }

    /// 마지막으로 연 exe 이름(FileExts MRU), UserChoice 없을 때 클래스 기본값을 덮는다
    fn open_with_mru_exe(ext: &str) -> Option<String> {
        let k = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(format!(r"{FILE_EXTS}\.{ext}\OpenWithList"), KEY_READ)
            .ok()?;
        let mru: String = k.get_value("MRUList").ok()?;
        let first = mru.chars().next()?;
        let exe: String = k.get_value(first.to_string()).ok()?;
        let exe = exe.trim();

        // 셸 자신의 "다른 앱 선택"({CLSID}\OpenWith.exe)은 프로그램이 아니다
        if exe.is_empty() || exe.to_lowercase().ends_with("openwith.exe") {
            return None;
        }
        Some(exe.to_string())
    }

    /// 이 앱의 exe 파일 이름, MRU 대조용
    fn our_exe_name() -> String {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_default()
    }

    /// 확장자 실제 상태, 우선순위 = UserChoice(Latest) > OpenWithList MRU > 클래스 연결
    /// 레지스트리 값만 읽는다, AssocQueryStringW 금지(캐시됨), (D4)
    pub fn status(ext: &str) -> super::AssocStatus {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let pid = prog_id(ext);

        let registered = hkcu
            .open_subkey_with_flags(format!(r"Software\Classes\.{ext}"), KEY_READ)
            .ok()
            .and_then(|k| k.get_value::<String, _>("").ok())
            .map(|v| v == pid)
            .unwrap_or(false);

        // 우리 ProgID 실재 여부, 부재 시 기본 앱이 우리여도 열기 불가
        let progid_exists = hkcu
            .open_subkey_with_flags(format!(r"Software\Classes\{pid}\shell\open\command"), KEY_READ)
            .is_ok();
        let mut broken = false;
        let mut stale = false;

        let (ours, other, hard) = match user_choice(ext) {
            // 명시 지정 최우선, 우리가 아니면 등록으로 역전 불가
            Some(Choice::Honored(choice)) => {
                let ours = choice.eq_ignore_ascii_case(&pid);
                broken = ours && !progid_exists;
                let other = (!ours).then(|| display_name(&choice));
                (ours, other, !ours)
            }
            // 우리를 가리키는데 버려졌다 = 우리 ProgID 소실, 다시 등록하면 된다
            Some(Choice::Stale(choice)) if choice.eq_ignore_ascii_case(&pid) => {
                broken = true;
                (false, None, false)
            }
            // 남의 옛 지정만 남음 = Windows 가 앱을 묻는다, 선택 창으로 고른다
            Some(Choice::Stale(_)) => {
                stale = true;
                (false, None, true)
            }
            // 명시 지정 없으면 사용 이력, 등록으로는 못 이겨 [강제설정] 필요
            None => match open_with_mru_exe(ext) {
                Some(exe) => {
                    let ours = exe.eq_ignore_ascii_case(&our_exe_name());
                    let other = (!ours).then(|| app_display_name(&exe));
                    (ours, other, !ours)
                }
                // 이력도 없는데 후보가 둘 이상 = 클래스 기본값을 안 쓰고 묻는다
                // 실측: .cbz 에 ZipMania·WorldView 둘 → 앱 선택, 하나뿐인 확장자는 클래스대로
                None if open_with_candidates(ext) > 1 => {
                    stale = true;
                    (false, None, true)
                }
                // 이력도 없으면 클래스 연결, 등록만으로 획득 가능
                None => {
                    let class = class_progid(ext);
                    let ours = class.eq_ignore_ascii_case(&pid);
                    let other = (!ours && !class.is_empty()).then(|| display_name(&class));
                    (ours, other, false)
                }
            },
        };

        super::AssocStatus { ext: ext.to_string(), registered, ours, other, hard, broken, stale }
    }

    /// ProgID 보유 프로그램 이름, 실행 명령의 exe → 버전 리소스
    /// 순서: ProductName → FileDescription → exe 파일 이름 → ProgID
    fn display_name(prog_id: &str) -> String {
        open_command_exe(prog_id)
            .and_then(|exe| exe_product_name(&exe))
            .unwrap_or_else(|| prog_id.to_string())
    }

    /// exe 이름만 아는 경우의 프로그램 이름, HKCR\Applications\<exe> + App Paths\<exe> 조회
    fn app_display_name(exe_name: &str) -> String {
        const APP_PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";

        let from_app_paths = || -> Option<String> {
            RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
                .open_subkey_with_flags(format!(r"{APP_PATHS}\{exe_name}"), KEY_READ)
                .ok()?
                .get_value::<String, _>("")
                .ok()
                .map(|v| v.trim().trim_matches('"').to_string())
                .filter(|v| !v.is_empty())
        };

        open_command_exe(&format!(r"Applications\{exe_name}"))
            .or_else(from_app_paths)
            .and_then(|exe| exe_product_name(&exe))
            .unwrap_or_else(|| {
                let name = exe_name.rsplit('\\').next().unwrap_or(exe_name);
                name.strip_suffix(".exe")
                    .or_else(|| name.strip_suffix(".EXE"))
                    .unwrap_or(name)
                    .to_string()
            })
    }

    /// shell\open\command → exe 경로
    fn open_command_exe(prog_id: &str) -> Option<String> {
        let cmd: String = RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT)
            .open_subkey_with_flags(format!(r"{prog_id}\shell\open\command"), KEY_READ)
            .ok()?
            .get_value("")
            .ok()?;

        let cmd = cmd.trim();
        // 따옴표 감싼 경로가 표준, 아니면 첫 공백까지를 exe 로 판정
        let exe = if let Some(rest) = cmd.strip_prefix('"') {
            rest.split('"').next()?
        } else {
            cmd.split_whitespace().next()?
        };
        (!exe.is_empty()).then(|| exe.to_string())
    }

    /// exe 버전 리소스 ProductName → FileDescription → 파일 이름
    fn exe_product_name(exe: &str) -> Option<String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        };

        let file_name = || {
            std::path::Path::new(exe)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
        };

        let wide: Vec<u16> = std::ffi::OsStr::new(exe)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
            if size == 0 {
                return file_name();
            }
            let mut buf = vec![0u8; size as usize];
            if GetFileVersionInfoW(
                PCWSTR(wide.as_ptr()),
                None,
                size,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
            )
            .is_err()
            {
                return file_name();
            }

            // 기록 언어는 파일마다 다르다, Translation 표 첫 항목 → 없으면 흔한 조합 시도
            let mut langs: Vec<String> = Vec::new();
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            let key: Vec<u16> = r"\VarFileInfo\Translation"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            if VerQueryValueW(
                buf.as_ptr() as *const std::ffi::c_void,
                PCWSTR(key.as_ptr()),
                &mut ptr,
                &mut len,
            )
            .as_bool()
                && len >= 4
                && !ptr.is_null()
            {
                let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
                langs.push(format!("{:04x}{:04x}", pair[0], pair[1]));
            }
            langs.push("040904b0".into()); // 영어(미국), 유니코드
            langs.push("041204b0".into()); // 한국어, 유니코드

            for field in ["ProductName", "FileDescription"] {
                for lang in &langs {
                    let key: Vec<u16> = format!(r"\StringFileInfo\{lang}\{field}")
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    let mut ptr = std::ptr::null_mut();
                    let mut len = 0u32;
                    if VerQueryValueW(
                        buf.as_ptr() as *const std::ffi::c_void,
                        PCWSTR(key.as_ptr()),
                        &mut ptr,
                        &mut len,
                    )
                    .as_bool()
                        && len > 0
                        && !ptr.is_null()
                    {
                        let s = String::from_utf16_lossy(std::slice::from_raw_parts(
                            ptr as *const u16,
                            len as usize,
                        ));
                        let s = s.trim_end_matches('\0').trim().to_string();
                        if !s.is_empty() {
                            return Some(s);
                        }
                    }
                }
            }
        }

        file_name()
    }

    /// 셸에 연결 변경 통지
    pub fn notify_shell() {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
}

// ── 공개 API ─────────────────────────────────────────────────────────────────

/// 설정 목록 → 연결 대상만, 목록에서 뺀 확장자(1.2.1 이하의 cbz)가 옛 설정에 남아도 다시 등록하지 않고 해제 (D3.40)
#[cfg(windows)]
fn known(wanted: &[String]) -> Vec<String> {
    wanted.iter().filter(|e| DEFAULT_ASSOC_EXTS.contains(&e.as_str())).cloned().collect()
}

/// 설정 목록에 맞춰 등록 동기화, 목록에 있으면 등록, 우리 것인데 없으면 해제, lang = 표시 이름 언어
#[cfg(windows)]
pub fn sync(wanted: &[String], lang: &str) -> std::io::Result<()> {
    let wanted = known(wanted);
    let current = imp::registered_exts();
    let mut changed = false;

    for ext in &current {
        if !wanted.iter().any(|w| w == ext) {
            imp::unregister(ext)?;
            changed = true;
        }
    }
    for ext in &wanted {
        // 등록 상태에도 재기록 — 포터블 이동 시 exe 경로 변동
        imp::register(ext, lang)?;
        changed = true;
    }

    // 선택 창 앱 이름, exe 하나에 한 번, 실패해도 등록은 세우지 않는다
    if wanted.is_empty() {
        imp::clear_app_name();
    } else {
        let _ = imp::set_app_name(lang);
    }

    if changed {
        imp::notify_shell();
    }
    Ok(())
}

/// 확장자 실제 상태(화면 표시용)
#[cfg(windows)]
pub fn status(exts: &[String]) -> Vec<AssocStatus> {
    exts.iter().map(|e| imp::status(e)).collect()
}

/// 셸에 연결 변경 통지, 사용자가 선택 창에서 바꾼 뒤에도 호출
#[cfg(windows)]
pub fn notify_shell() {
    imp::notify_shell();
}

// 비-Windows 스텁
#[cfg(not(windows))]
pub fn sync(_wanted: &[String], _lang: &str) -> std::io::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn status(_exts: &[String]) -> Vec<AssocStatus> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    use super::{app_name, prog_id, type_name};

    /// 연결 목록은 전부 압축모듈이 여는 확장자여야 함
    #[test]
    fn 연결_확장자는_전부_열_수_있다() {
        for ext in super::DEFAULT_ASSOC_EXTS {
            assert!(
                zipmania_archive::READ_EXTS.contains(ext),
                "{ext} 는 READ_EXTS 에 없다 — 연결해도 열지 못한다"
            );
        }
    }

    /// 옛 설정에 남은 cbz 는 등록하지 않는다, 열기 지원은 그대로
    #[test]
    fn 목록에서_뺀_확장자는_등록하지_않는다() {
        let old: Vec<String> = ["zip", "cbz", "7z"].iter().map(|s| s.to_string()).collect();
        assert_eq!(super::known(&old), ["zip", "7z"]);
        assert!(zipmania_archive::READ_EXTS.contains(&"cbz"));
    }

    #[test]
    fn progid_는_앱_접두사를_갖는다() {
        assert_eq!(prog_id("zip"), "ZipMania.zip");
        assert_eq!(prog_id("7z"), "ZipMania.7z");
    }

    #[test]
    fn 표시_이름은_언어를_따른다() {
        assert_eq!(type_name("zip", "ko"), "ZIP 압축 파일");
        assert_eq!(type_name("zip", "en"), "ZIP Archive");
        assert_eq!(type_name("zip", "ja"), "ZIP アーカイブ");
        assert_eq!(type_name("zip", "zh-Hans"), "ZIP 压缩文件");
        // 모르는 언어는 영어로 떨어진다(빈 문자열 포함)
        assert_eq!(type_name("egg", ""), "EGG Archive");
    }

    /// 표에서 빠진 언어는 조용히 영어가 된다, 그걸 잡는다
    #[test]
    fn 지원_언어는_영어로_떨어지지_않는다() {
        for lang in zipmania_i18n::LANGS.into_iter().filter(|&l| l != "en") {
            assert_ne!(
                type_name("zip", lang),
                type_name("zip", "xx"),
                "{lang} 유형 이름이 없다"
            );
        }
    }

    /// 앱 이름과 유형 이름은 다른 값
    #[test]
    fn 앱_이름은_유형_이름과_다르다() {
        assert_eq!(app_name("ko"), "집매니아");
        assert_eq!(app_name("en"), "ZipMania");
        assert_eq!(app_name(""), "ZipMania");
        assert_ne!(app_name("ko"), type_name("zip", "ko"));
    }
}

/// macOS Info.plist 대조, 문서 유형 = READ_EXTS 정본 + 기본 연결 목록, 서비스 이름 = 정본 영어 (D3.22)
#[cfg(test)]
mod info_plist_tests {
    use std::collections::BTreeSet;

    use super::DEFAULT_ASSOC_EXTS;

    const PLIST: &str = include_str!("../macos/Info.plist");

    /// 시스템 유형이 있는 확장자(macOS 15 실측), 나머지는 우리 유형을 들여온다
    const SYSTEM: &[(&str, &str)] = &[
        ("7z", "org.7-zip.7-zip-archive"),
        ("zip", "public.zip-archive"),
        ("jar", "com.sun.java-archive"),
        ("rar", "com.rarlab.rar-archive"),
        ("cab", "com.microsoft.cab"),
        ("tar", "public.tar-archive"),
        ("gz", "org.gnu.gnu-zip-archive"),
        ("gzip", "org.gnu.gnu-zip-archive"),
        ("tgz", "org.gnu.gnu-zip-tar-archive"),
        ("bz2", "public.bzip2-archive"),
        ("tbz", "public.tar-bzip2-archive"),
        ("tbz2", "public.tar-bzip2-archive"),
        ("xz", "org.tukaani.xz-archive"),
        ("txz", "org.tukaani.tar-xz-archive"),
        ("z", "public.z-archive"),
        ("iso", "public.iso-image"),
        ("img", "com.apple.disk-image-udif"),
        ("dmg", "com.apple.disk-image-udif"),
        ("cpio", "public.cpio-archive"),
        ("xar", "com.apple.xar-archive"),
        ("pkg", "com.apple.installer-package-archive"),
    ];

    /// key 다음부터 end 앞까지
    fn between<'a>(s: &'a str, key: &str, end: &str) -> &'a str {
        let i = s.find(key).unwrap_or_else(|| panic!("{key} 없음")) + key.len();
        let j = s[i..].find(end).map(|j| i + j).unwrap_or(s.len());
        &s[i..j]
    }

    /// 모든 string 값
    fn strings(s: &str) -> Vec<String> {
        s.split("<string>").skip(1).filter_map(|t| t.split("</string>").next()).map(str::to_string).collect()
    }

    fn uti(ext: &str) -> String {
        SYSTEM.iter().find(|(e, _)| *e == ext).map(|(_, u)| u.to_string()).unwrap_or(format!("net.kilho.zipmania.{ext}"))
    }

    #[test]
    fn info_plist_가_정본을_덮는다() {
        let read: BTreeSet<&str> = zipmania_archive::READ_EXTS.iter().copied().collect();
        let system: BTreeSet<&str> = SYSTEM.iter().map(|(e, _)| *e).collect();
        assert!(system.is_subset(&read), "정본에 없는 시스템 표: {:?}", system.difference(&read).collect::<Vec<_>>());

        // 들여온 유형 = 정본 - 시스템 표, 식별자 규칙 net.kilho.zipmania.<ext>
        let imported = between(PLIST, "<key>UTImportedTypeDeclarations</key>", "<key>NSServices</key>");
        let mut ours = BTreeSet::new();
        for d in imported.split("<key>UTTypeIdentifier</key>").skip(1) {
            let id = strings(&d[..d.find("</string>").unwrap()]);
            let ext = strings(between(d, "<key>public.filename-extension</key>", "</array>"));
            assert_eq!(ext.len(), 1);
            assert_eq!(id, [format!("net.kilho.zipmania.{}", ext[0])]);
            assert!(ours.insert(ext[0].clone()), "중복 {}", ext[0]);
        }
        let want: BTreeSet<String> = read.difference(&system).map(|e| e.to_string()).collect();
        assert_eq!(ours, want);

        // 문서 유형 = 모든 확장자의 유형, 기본 연결 목록은 Default 순위
        let docs = between(PLIST, "<key>CFBundleDocumentTypes</key>", "<key>UTImportedTypeDeclarations</key>");
        let mut default = BTreeSet::new();
        let mut all = BTreeSet::new();
        for d in docs.split("<key>CFBundleTypeName</key>").skip(1) {
            let rank = strings(between(d, "<key>LSHandlerRank</key>", "</string>"));
            let types = strings(between(d, "<key>LSItemContentTypes</key>", "</array>"));
            if rank == ["Default"] {
                default.extend(types.iter().cloned());
            }
            all.extend(types);
        }
        for ext in &read {
            assert!(all.contains(&uti(ext)), "{ext} 의 유형이 문서 유형에 없음");
        }
        for ext in DEFAULT_ASSOC_EXTS {
            assert!(default.contains(&uti(ext)), "{ext} 는 Default 순위여야 함");
        }
    }

    #[test]
    fn info_plist_서비스_이름이_정본과_같다() {
        let services = between(PLIST, "<key>NSServices</key>", "</plist>");
        let titles: Vec<String> = services
            .split("<key>NSMenuItem</key>")
            .skip(1)
            .map(|d| strings(between(d, "<key>default</key>", "</dict>")).remove(0))
            .collect();
        let want: Vec<String> = zipmania_i18n::MAC_SERVICE_KEYS.iter().map(|k| zipmania_i18n::text(k, "en").to_string()).collect();
        assert_eq!(titles, want);
    }
}

/// 설치 스크립트의 HKLM 연결 사본 대조, .iss 는 빌드에 참여하지 않는다 (D3.7)
#[cfg(all(test, windows))]
mod iss_tests {
    const ISS: &str = include_str!("../../ZipMania.iss");

    fn has(sub: &str, name: &str, data: &str) -> bool {
        ISS.lines().any(|l| {
            l.starts_with("Root: \"HKLM\"")
                && l.contains(&format!("Subkey: \"{sub}\""))
                && l.contains(&format!("ValueName: \"{name}\""))
                && l.contains(&format!("ValueData: {data}"))
        })
    }

    #[test]
    fn 설치_스크립트가_hklm_연결을_쓴다() {
        let cmd = r#""""{app}\ZipMania.exe"" --launch ""%1""""#;
        for ext in super::DEFAULT_ASSOC_EXTS {
            let pid = super::prog_id(ext);
            let key = format!(r"Software\Classes\{pid}");
            let icon = format!("\"{}\"", crate::assoc_icon::icon_ref(r"{app}\ZipMania.exe", ext));
            assert!(has(&format!(r"{key}\DefaultIcon"), "", &icon), "{ext} 아이콘이 icon_ref 와 다름");
            assert!(has(&format!(r"{key}\shell\open\command"), "", cmd), "{ext} 실행 명령이 다름");
            assert!(
                has(r"Software\ZipMania\Capabilities\FileAssociations", &format!(".{ext}"), &format!("\"{pid}\"")),
                "{ext} Capabilities 누락"
            );
            assert!(
                has(r"Software\Classes\Applications\ZipMania.exe\SupportedTypes", &format!(".{ext}"), "\"\""),
                "{ext} SupportedTypes 누락"
            );
        }
        assert!(has(r"Software\Classes\Applications\ZipMania.exe\shell\open\command", "", cmd), "Applications 실행 명령이 다름");
        // 1.2.1 이하가 쓴 cbz 는 쓰지 않고 지운다
        for l in ISS.lines().filter(|l| l.starts_with("Root:") && l.contains("cbz")) {
            assert!(l.contains("ValueType: none") && (l.contains("Flags: deletekey") || l.contains("Flags: deletevalue")), "{l}");
        }
    }
}

