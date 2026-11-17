//! 탐색기 우클릭 통합 등록, IContextMenu 셸 확장(ZipManiaShell.dll, CLSID 1개) → HKCU 와 HKLM 둘 다(반디집과 같은 형태)
//! 자리 = *\ShellEx\ContextMenuHandlers\ZipMania, Directory\ShellEx\… CLSID 는 ZipManiaShell.cpp 와 동일(D3.7)
//! 등록 판정 = CLSID InprocServer32 + 핸들러 키 2개 + DLL 파일 실재, 셋 모두
//! 메뉴 등록 = sync_all 한 곳, Win11 은 스파스 MSIX + 클래식 HKCU 둘 다(기본 메뉴 = 패키지, 레거시 메뉴 = 클래식), 그 아래는 클래식만
//! HKCU 만으로는 메뉴가 안 뜨는 PC 가 있음, HKLM = 설치기 [Registry] + 앱도 매번 시도 (D3.7)


/// 컨텍스트 메뉴 핸들러 CLSID — ZipManiaShell.cpp 의 상수와 반드시 일치
#[cfg(windows)]
pub const CLSID_MENU: &str = "{02BEA257-B0A9-4B99-9A99-F3F61885D771}";

/// 셸 확장 DLL 파일명
pub const SHELLEXT_DLL: &str = "ZipManiaShell.dll";

/// 셸 확장 파일이 놓이는 설치 루트 기준 하위 폴더
pub const SHELLEXT_DIR: &str = r"shell\x64";

/// 컨텍스트 메뉴 핸들러 등록 이름(ShellEx\ContextMenuHandlers 하위 키)
#[cfg(windows)]
const HANDLER_NAME: &str = "ZipMania";

// ── Windows 구현 ─────────────────────────────────────────────────────────────

#[cfg(windows)]
mod imp {
    use super::{CLSID_MENU, HANDLER_NAME};
    use std::io;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::{HKEY, RegKey};

    // 핸들러를 붙일 셸 컨텍스트(모든 파일 + 폴더)
    fn handler_targets() -> [String; 2] {
        [
            format!(r"Software\Classes\*\ShellEx\ContextMenuHandlers\{HANDLER_NAME}"),
            format!(r"Software\Classes\Directory\ShellEx\ContextMenuHandlers\{HANDLER_NAME}"),
        ]
    }

    fn exe_path() -> io::Result<String> {
        Ok(std::env::current_exe()?.to_string_lossy().to_string())
    }

    fn delete_tree(hive: HKEY, rel: &str) {
        let _ = RegKey::predef(hive).delete_subkey_all(rel);
    }

    /// hive(HKCU 또는 HKLM)에 CLSID + 핸들러 키, ExePath 는 HKCU 에만 (D3.7)
    pub fn register(hive: HKEY, dll: &str) -> io::Result<()> {
        let root = RegKey::predef(hive);

        // DLL 이 실행할 exe 경로 기록(DLL 과 exe 폴더가 달라도 동작), DLL 은 HKCU 에서 읽는다
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (meta, _) = hkcu.create_subkey(r"Software\ZipMania\ShellExt")?;
        meta.set_value("ExePath", &exe_path()?)?;

        // CLSID in-proc 서버
        let base = format!(r"Software\Classes\CLSID\{CLSID_MENU}");
        let (k, _) = root.create_subkey(&base)?;
        k.set_value("", &"ZipMania Shell Menu")?;
        let (inproc, _) = root.create_subkey(format!(r"{base}\InprocServer32"))?;
        inproc.set_value("", &dll)?;
        inproc.set_value("ThreadingModel", &"Apartment")?;

        // 컨텍스트 메뉴 핸들러 연결(모든 파일 + 폴더), (기본값 = CLSID)
        for rel in handler_targets() {
            let (h, _) = root.create_subkey(&rel)?;
            h.set_value("", &CLSID_MENU)?;
        }

        Ok(())
    }

    /// hive 에 등록한 키 제거, HKCU 면 ExePath 도
    pub fn unregister(hive: HKEY) -> io::Result<()> {
        for rel in handler_targets() {
            delete_tree(hive, &rel);
        }
        delete_tree(hive, &format!(r"Software\Classes\CLSID\{CLSID_MENU}"));
        if hive == HKEY_CURRENT_USER {
            delete_tree(hive, r"Software\ZipMania\ShellExt");
        }
        Ok(())
    }

    /// 등록 흔적 유무, CLSID 나 핸들러 키 중 하나라도 남아 있으면 true
    pub fn has_traces(hive: HKEY) -> bool {
        let root = RegKey::predef(hive);
        let clsid = format!(r"Software\Classes\CLSID\{CLSID_MENU}");
        if root.open_subkey_with_flags(&clsid, KEY_READ).is_ok() {
            return true;
        }
        handler_targets()
            .iter()
            .any(|rel| root.open_subkey_with_flags(rel, KEY_READ).is_ok())
    }

    // 핸들러 키 2개가 모두 우리 CLSID 를 가리키는지
    fn handlers_linked(hive: HKEY) -> bool {
        let root = RegKey::predef(hive);
        handler_targets().iter().all(|rel| {
            root.open_subkey_with_flags(rel, KEY_READ)
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok())
                .is_some_and(|v: String| v.eq_ignore_ascii_case(CLSID_MENU))
        })
    }

    /// 등록 여부, CLSID 와 핸들러 키 2개와 실제 DLL 파일이 모두 성립할 때만 true
    /// 셋 중 하나만 봐서는 부분 등록이 정상으로 읽혀 sync 가 영원히 복구하지 않음
    pub fn is_registered(hive: HKEY) -> bool {
        let Some(dll) = registered_dll(hive) else {
            return false;
        };
        if !std::path::Path::new(&dll).is_file() {
            return false;
        }
        handlers_linked(hive)
    }

    /// 현재 등록된 DLL 경로(InprocServer32 기본값)
    pub fn registered_dll(hive: HKEY) -> Option<String> {
        let k = RegKey::predef(hive)
            .open_subkey_with_flags(
                format!(r"Software\Classes\CLSID\{CLSID_MENU}\InprocServer32"),
                KEY_READ,
            )
            .ok()?;
        k.get_value::<String, _>("").ok()
    }

    /// 셸에 연결 변경 통지
    pub fn notify_shell() {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
}

// ── 공개 API(플랫폼 무관 래퍼) ───────────────────────────────────────────────

#[cfg(windows)]
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

/// 탐색기 통합 등록(DLL 절대경로, HKCU), 성공 시 셸 갱신
#[cfg(all(test, windows))]
pub fn register(dll: &str) -> std::io::Result<()> {
    let r = imp::register(HKEY_CURRENT_USER, dll);
    if r.is_ok() {
        imp::notify_shell();
    }
    r
}

/// 탐색기 통합 등록 제거, HKCU 와 HKLM 둘 다(HKLM 은 권한이 없으면 남음, DLL 이 shell_integration 을 보고 메뉴를 거름)
#[cfg(windows)]
pub fn unregister() -> std::io::Result<()> {
    let r = imp::unregister(HKEY_CURRENT_USER);
    if imp::has_traces(HKEY_LOCAL_MACHINE) {
        let _ = imp::unregister(HKEY_LOCAL_MACHINE);
    }
    imp::notify_shell();
    r
}

/// 현재 등록 여부(HKCU)
#[cfg(all(test, windows))]
pub fn is_registered() -> bool {
    imp::is_registered(HKEY_CURRENT_USER)
}

/// 설정에 맞춰 등록 동기화(dll = 셸 확장 절대경로)
/// HKCU, HKLM 둘 다 시도, HKLM 은 권한이 없으면 실패를 무시(반디집과 같은 방식) (D3.7)
#[cfg(windows)]
pub fn sync(enabled: bool, dll: &str) {
    let mut changed = false;
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if enabled {
            if !imp::is_registered(hive) || imp::registered_dll(hive).as_deref() != Some(dll) {
                changed |= imp::register(hive, dll).is_ok();
            }
        } else if imp::has_traces(hive) {
            // 못 지운 HKLM(비승격) = 그대로, 메뉴는 DLL 이 설정을 보고 비움
            let _ = imp::unregister(hive);
            changed |= !imp::has_traces(hive);
        }
    }
    if changed {
        imp::notify_shell();
    }
}

/// 메뉴 등록 경로 선택, root = 설치 루트(ZipMania.exe 가 있는 자리 = 패키지 외부 위치)
/// dll = 셸 확장 절대경로(root 아래 SHELLEXT_DIR), 둘은 같은 폴더가 아니다
/// wait = 패키지 등록 완료까지 대기, 설치/갱신(/inst) 전용, 그 밖은 백그라운드 스레드에서 매번 재등록(반디집과 같은 방식)
/// Win11 은 패키지 + 클래식 둘 다, 레거시 메뉴에서는 패키지 루트가 스스로 숨는다(InLegacyMenu) (D3.7)
#[cfg(windows)]
pub fn sync_all(enabled: bool, root: &std::path::Path, dll: &str, wait: bool) {
    // 끄기 = 클래식 등록만 제거, 패키지는 유지(사용 중이면 제거가 수십 초 막힘), 메뉴는 DLL 이 설정을 보고 비움 (D3.7)
    if !enabled {
        sync(false, dll);
        return;
    }

    // UAC 상태와 무관하게 패키지, 클래식은 성패와 무관하게 유지(클래식 메뉴 강제 키 PC 의 레거시 메뉴엔 패키지 동사가 없다)
    if crate::msix::is_win11() {
        // 매번 재등록 = 등록은 남았는데 메뉴가 안 뜨는 상태의 자가 복구, 사용 중이면 수십 초 걸려 UI 스레드에서 기다리지 않음
        if wait {
            let _ = crate::msix::register(root);
        } else {
            let root = root.to_path_buf();
            std::thread::spawn(move || {
                let _ = crate::msix::register(&root);
            });
        }
    } else {
        let _ = crate::msix::unregister();
    }

    sync(true, dll);
}

#[cfg(not(windows))]
pub fn sync_all(_enabled: bool, _root: &std::path::Path, _dll: &str, _wait: bool) {}

/// 실제 HKCU 를 건드리므로 시작 전 상태를 떠 두고 Drop 에서 되돌린다
#[cfg(all(test, windows))]
mod reg_tests {
    use super::*;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    struct Restore(Option<String>);

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = imp::unregister(HKEY_CURRENT_USER);
            // 승격 실행이면 sync 가 HKLM 에도 테스트 경로를 씀, 그것만 제거
            let me = std::env::current_exe().unwrap().to_string_lossy().to_string();
            if imp::registered_dll(HKEY_LOCAL_MACHINE).as_deref() == Some(me.as_str()) {
                let _ = imp::unregister(HKEY_LOCAL_MACHINE);
            }
            if let Some(dll) = self.0.take() {
                let _ = imp::register(HKEY_CURRENT_USER, &dll);
            }
        }
    }

    #[test]
    fn 부분_등록은_등록으로_치지_않는다() {
        let _restore = Restore(if is_registered() { imp::registered_dll(HKEY_CURRENT_USER) } else { None });

        // DLL 자리에 실재하는 파일이 필요, 테스트 실행 파일로 대신한다
        let dll = std::env::current_exe().unwrap().to_string_lossy().to_string();
        let dir_key = format!(
            r"Software\Classes\Directory\ShellEx\ContextMenuHandlers\{HANDLER_NAME}"
        );

        register(&dll).unwrap();
        assert!(is_registered());

        // 핸들러 키 소실 = 메뉴가 뜨지 않는 상태, CLSID 만 보면 정상으로 읽힌다
        RegKey::predef(HKEY_CURRENT_USER)
            .delete_subkey_all(&dir_key)
            .unwrap();
        assert!(!is_registered(), "핸들러 키가 없는데 등록으로 판정");
        assert!(imp::has_traces(HKEY_CURRENT_USER), "CLSID 가 남았는데 흔적 없음으로 판정");

        // 판정이 옳아야 sync 가 스스로 복구한다
        sync(true, &dll);
        assert!(is_registered(), "sync 가 복구하지 못함");

        // DLL 파일 소실도 같다, CoCreateInstance 가 실패해 메뉴가 뜨지 않는다
        register(&format!(r"Z:\none\ZipManiaShell.dll")).unwrap();
        assert!(!is_registered(), "DLL 이 없는데 등록으로 판정");

        unregister().unwrap();
        assert!(!imp::has_traces(HKEY_CURRENT_USER));
    }
}

/// 설치 스크립트의 HKLM 핸들러 키 사본 대조, .iss 는 빌드에 참여하지 않는다
#[cfg(all(test, windows))]
mod iss_tests {
    const ISS: &str = include_str!("../../ZipMania.iss");

    #[test]
    fn 설치_스크립트가_hklm_핸들러_키를_쓴다() {
        let clsid = format!("{{{}", super::CLSID_MENU);
        for target in ["*", "Directory"] {
            let key = format!(r"Software\Classes\{target}\ShellEx\ContextMenuHandlers\{}", super::HANDLER_NAME);
            let line = ISS
                .lines()
                .find(|l| l.starts_with("Root: \"HKLM\"") && l.contains(&key))
                .unwrap_or_else(|| panic!("{key} 줄 없음"));
            assert!(line.contains(&clsid), "{key} 의 CLSID 가 CLSID_MENU 와 다름");
            assert!(line.contains("uninsdeletekey"), "{key} 제거 플래그 없음");
        }

        // CLSID 와 DLL 자리, 승격 탐색기는 HKCU CLSID 도 읽지 않는다
        let clsid_key = format!(r"Software\Classes\CLSID\{clsid}");
        let dll = format!(r"{{app}}\{}\{}", super::SHELLEXT_DIR, super::SHELLEXT_DLL);
        assert!(
            ISS.lines().any(|l| l.contains(&format!("{clsid_key}\\InprocServer32\"")) && l.contains(&dll)),
            "HKLM InprocServer32 줄이 없거나 DLL 자리가 다름"
        );
        assert!(
            ISS.lines().any(|l| l.contains(&format!("{clsid_key}\"")) && l.contains("uninsdeletekey")),
            "HKLM CLSID 키 제거 플래그 없음"
        );
    }
}
