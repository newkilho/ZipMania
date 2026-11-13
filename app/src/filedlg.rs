//! 네이티브 파일 대화상자(IFileOpenDialog, IFileSaveDialog), 파일/폴더 추가, 아카이브 열기, 저장 위치
//! 호출 스레드 = UI 스레드(STA, wnd::init_process 가 OleInitialize), 대화상자가 도는 동안 메시지 루프는 셸 것
//! macOS = NSOpenPanel, NSSavePanel 을 runModal 로(시트는 리스너 안에서 값을 못 받음), owner 미사용 (D3.22)

#[cfg(target_os = "macos")]
pub use mac::{pick_archive, pick_paths, pick_save};

#[cfg(windows)]
use windows::Win32::Foundation::HWND;

/// 파일 또는 폴더 여러 개 선택, 취소 = 빈 목록
#[cfg(windows)]
pub fn pick_paths(owner: HWND, title: &str, folders: bool) -> Vec<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    };

    unsafe {
        let Ok(dlg) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) else {
            return Vec::new();
        };
        let mut opts = dlg.GetOptions().unwrap_or_default();
        opts |= FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
        if folders {
            opts |= FOS_PICKFOLDERS;
        }
        let _ = dlg.SetOptions(opts);
        let _ = dlg.SetTitle(&HSTRING::from(title));
        if dlg.Show(Some(owner)).is_err() {
            return Vec::new();
        }
        let Ok(items) = dlg.GetResults() else { return Vec::new() };
        let n = items.GetCount().unwrap_or(0);
        (0..n).filter_map(|i| items.GetItemAt(i).ok()).filter_map(|it| item_path(&it)).collect()
    }
}

/// 아카이브 하나 선택, 필터 = READ_EXTS 전체 + 모든 파일(정본을 직접 읽으므로 사본 없음), 취소 = None
#[cfg(windows)]
pub fn pick_archive(owner: HWND, title: &str, archive_label: &str, all_label: &str) -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM};

    unsafe {
        let dlg = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dlg.GetOptions().unwrap_or_default();
        opts |= FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
        let _ = dlg.SetOptions(opts);
        let _ = dlg.SetTitle(&HSTRING::from(title));
        let spec: Vec<String> = zipmania_archive::READ_EXTS.iter().map(|e| format!("*.{e}")).collect();
        let names = [HSTRING::from(archive_label), HSTRING::from(all_label)];
        let specs = [HSTRING::from(spec.join(";")), HSTRING::from("*.*")];
        let types: Vec<COMDLG_FILTERSPEC> = names
            .iter()
            .zip(&specs)
            .map(|(n, s)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(s.as_ptr()) })
            .collect();
        let _ = dlg.SetFileTypes(&types);
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        item_path(&item)
    }
}

/// 저장 위치 선택, filters = (표시 이름, 확장자) 목록, default = 기본 폴더 + 파일명, 취소 = None
#[cfg(windows)]
pub fn pick_save(owner: HWND, title: &str, default: &str, filters: &[(String, String)]) -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
        FOS_OVERWRITEPROMPT,
    };

    unsafe {
        let dlg = CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dlg.GetOptions().unwrap_or_default();
        opts |= FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT;
        let _ = dlg.SetOptions(opts);
        let _ = dlg.SetTitle(&HSTRING::from(title));
        // 필터 문자열은 SetFileTypes 가 돌아올 때까지 살아 있어야 한다
        let names: Vec<HSTRING> = filters.iter().map(|(n, _)| HSTRING::from(n.as_str())).collect();
        let specs: Vec<HSTRING> = filters.iter().map(|(_, e)| HSTRING::from(format!("*.{e}"))).collect();
        let types: Vec<COMDLG_FILTERSPEC> = names
            .iter()
            .zip(&specs)
            .map(|(n, s)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(s.as_ptr()) })
            .collect();
        if !types.is_empty() {
            let _ = dlg.SetFileTypes(&types);
        }
        let p = std::path::Path::new(default);
        if let Some(name) = p.file_name() {
            let _ = dlg.SetFileName(&HSTRING::from(name.to_string_lossy().as_ref()));
            // 기본 확장자 = 필터 선택과 맞춘다
            if let Some(ext) = p.extension().map(|e| e.to_string_lossy().to_lowercase()) {
                let _ = dlg.SetDefaultExtension(&HSTRING::from(ext.as_str()));
                if let Some(i) = filters.iter().position(|(_, e)| *e == ext) {
                    let _ = dlg.SetFileTypeIndex(i as u32 + 1);
                }
            }
        }
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.to_string_lossy().as_ref()), None) {
                let _ = dlg.SetFolder(&item);
            }
        }
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        item_path(&item)
    }
}

#[cfg(windows)]
unsafe fn item_path(it: &windows::Win32::UI::Shell::IShellItem) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;
    let raw = it.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = raw.to_string().ok();
    CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
    s
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSSavePanel};
    use objc2_foundation::{NSArray, NSString, NSURL};

    use crate::wnd::HWND;

    fn panel_paths(panel: &NSOpenPanel) -> Vec<String> {
        let urls = panel.URLs();
        (0..urls.count()).filter_map(|i| urls.objectAtIndex(i).path().map(|p| p.to_string())).collect()
    }

    /// 파일 또는 폴더 여러 개 선택, 취소 = 빈 목록
    pub fn pick_paths(_owner: HWND, title: &str, folders: bool) -> Vec<String> {
        let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(!folders);
        panel.setCanChooseDirectories(folders);
        panel.setAllowsMultipleSelection(true);
        // 패널은 창 제목을 보이지 않음, 안내 줄에
        panel.setMessage(Some(&NSString::from_str(title)));
        if panel.runModal() != NSModalResponseOK {
            return Vec::new();
        }
        panel_paths(&panel)
    }

    /// 아카이브 하나 선택, 필터 = READ_EXTS 전체(정본 직접), 취소 = None
    pub fn pick_archive(_owner: HWND, title: &str, _archive_label: &str, _all_label: &str) -> Option<String> {
        let mtm = MainThreadMarker::new()?;
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setMessage(Some(&NSString::from_str(title)));
        let exts: Vec<_> = zipmania_archive::READ_EXTS.iter().map(|e| NSString::from_str(e)).collect();
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&exts)));
        if panel.runModal() != NSModalResponseOK {
            return None;
        }
        panel_paths(&panel).into_iter().next()
    }

    /// 저장 위치 선택, default = 기본 폴더 + 파일명, 확장자는 default 의 것, 취소 = None
    pub fn pick_save(_owner: HWND, title: &str, default: &str, _filters: &[(String, String)]) -> Option<String> {
        let mtm = MainThreadMarker::new()?;
        let panel = NSSavePanel::savePanel(mtm);
        panel.setCanCreateDirectories(true);
        panel.setMessage(Some(&NSString::from_str(title)));
        let p = std::path::Path::new(default);
        if let Some(ext) = p.extension() {
            let ext = NSString::from_str(&ext.to_string_lossy());
            #[allow(deprecated)]
            panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ext])));
            panel.setAllowsOtherFileTypes(true);
        }
        // 이름 칸이 비면 저장 단추가 잠김
        if let Some(name) = p.file_name() {
            panel.setNameFieldStringValue(&NSString::from_str(&name.to_string_lossy()));
        }
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
            panel.setDirectoryURL(Some(&url));
        }
        if panel.runModal() != NSModalResponseOK {
            return None;
        }
        panel.URL()?.path().map(|p| p.to_string())
    }
}
