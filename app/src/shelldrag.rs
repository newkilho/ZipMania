//! 파일 목록 Shell DnD, 커스텀 IDataObject(CF_HDROP) → DoDragDrop, 버튼을 놓는 순간 캐시 폴더로 해제 후 드롭
//! GetData 에서 풀지 않는다(D3.15), UI 스레드(STA)에서 begin 을 부르면 드래그가 끝날 때까지 돌아오지 않는다

use zipmania_archive::ZipManiaError;

/// 드래그로 내보낼 항목 하나(아카이브 내부 파일 → 임시 폴더에 만들 상대 경로)
#[derive(Debug, Clone)]
pub struct DragItem {
    pub rel_name: String,
    pub inner_path: String,
}

/// 선택 내부 경로 → 실제 파일 항목 목록, 파일 = 그 하나, 폴더 = 하위 전부(구조 유지), 중복 제거
pub fn resolve_items(
    entries: &[zipmania_archive::ArchiveEntry],
    selected: &[String],
) -> Vec<DragItem> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for sel in selected {
        let p = sel.replace('\\', "/");
        // 선택 경로의 부모까지 길이(그 아래를 상대 경로로 만들기 위함)
        let parent_len = p.rfind('/').map(|i| i + 1).unwrap_or(0);
        let dir_prefix = format!("{p}/");

        for e in entries {
            if e.is_dir {
                continue;
            }
            let ep = e.path.replace('\\', "/");
            let is_target = ep == p || ep.starts_with(&dir_prefix);
            if !is_target {
                continue;
            }
            if !seen.insert(ep.clone()) {
                continue;
            }
            let rel = &ep[parent_len.min(ep.len())..];
            out.push(DragItem {
                rel_name: rel.replace('/', "\\"),
                inner_path: ep.clone(),
            });
        }
    }
    out
}

/// DoDragDrop 결과, hr = 반환 HRESULT, effect = 드롭이 실제로 수행한 동작
/// asked = 드롭 대상이 CF_HDROP 를 요청했나
#[derive(Debug)]
pub struct DragOutcome {
    pub hr: i32,
    pub effect: u32,
    pub asked: bool,
}

/// 놓는 순간 부르는 해제, 인자 = 아카이브 캐시 폴더, true 면 드롭 진행(전부 풀림), false 면 드롭 취소
pub type ExtractOnDrop = Box<dyn FnMut(&std::path::Path) -> bool>;

#[cfg(windows)]
fn do_shell_drag(archive: &str, items: Vec<DragItem>, extract: ExtractOnDrop) -> DragOutcome {
    imp::run(crate::cache::archive_temp_dir(archive), items, extract)
}

#[cfg(not(windows))]
fn do_shell_drag(_archive: &str, _items: Vec<DragItem>, _extract: ExtractOnDrop) -> DragOutcome {
    DragOutcome { hr: -1, effect: 0, asked: false }
}

/// 항목의 셸 드래그 시작, 버튼을 놓는 순간 extract 가 캐시 폴더로 푼 뒤 드롭(반디집과 같은 방식, D3.15)
/// 결과를 삼키지 않는다, 조용히 끝나면 사용자는 드래그가 안 먹는 줄 안다
pub fn begin(archive: &str, items: Vec<DragItem>, extract: ExtractOnDrop) -> Result<(), ZipManiaError> {
    if items.is_empty() {
        return Err(ZipManiaError::new("not_found", "드래그할 파일이 없습니다."));
    }
    let out = do_shell_drag(archive, items, extract);
    if out.hr < 0 {
        return Err(ZipManiaError::new("drag_failed", format!("DoDragDrop 실패 (0x{:08X})", out.hr as u32)));
    }
    // 복사가 일어났는데 목록을 가져가지 않았다 = 받는 쪽이 CF_HDROP 를 읽지 않음
    if out.effect != 0 && !out.asked {
        return Err(ZipManiaError::new("drag_failed", "드롭 대상이 파일 목록을 가져가지 않았습니다."));
    }
    Ok(())
}

/// 캐시 폴더에 이미 다 풀려 있나(더블클릭 실행, 앞선 드래그와 공유), 안전하지 않은 항목은 셈에서 뺀다
pub fn all_cached(base: &std::path::Path, items: &[DragItem]) -> bool {
    items
        .iter()
        .filter_map(|i| crate::cache::inner_dest_path(base, &i.inner_path))
        .all(|p| p.is_file())
}

#[cfg(windows)]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::mem::ManuallyDrop;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use windows::core::{implement, Error, Result, BOOL, HRESULT};
    use windows::Win32::Foundation::{HGLOBAL, POINT};
    use windows::Win32::System::Com::{
        IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumFORMATETC_Impl,
        IEnumSTATDATA, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0,
        TYMED_HGLOBAL,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND};
    use windows::Win32::System::Ole::{
        DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, DROPEFFECT, DROPEFFECT_COPY,
    };
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::Shell::DROPFILES;

    use super::{all_cached, DragItem, DragOutcome, ExtractOnDrop};

    // 표준 HRESULT 상수(윈도우 헤더 값)
    const S_OK: HRESULT = HRESULT(0);
    const S_FALSE: HRESULT = HRESULT(1);
    const E_NOTIMPL: HRESULT = HRESULT(0x8000_4001u32 as i32);
    const E_OUTOFMEMORY: HRESULT = HRESULT(0x8007_000Eu32 as i32);
    const DV_E_FORMATETC: HRESULT = HRESULT(0x8004_0064u32 as i32);
    const OLE_E_ADVISENOTSUPPORTED: HRESULT = HRESULT(0x8004_0003u32 as i32);
    const DRAGDROP_S_DROP: HRESULT = HRESULT(0x0004_0100u32 as i32);
    const DRAGDROP_S_CANCEL: HRESULT = HRESULT(0x0004_0101u32 as i32);
    const DRAGDROP_S_USEDEFAULTCURSORS: HRESULT = HRESULT(0x0004_0102u32 as i32);
    const MK_LBUTTON: u32 = 0x0001;

    /// CF_HDROP(파일 경로 목록), 등록 불필요
    const CF_HDROP: u16 = 15;

    /// 열거자용 포맷 사양(작고 Copy 가능)
    #[derive(Clone, Copy)]
    struct FmtSpec {
        cf: u16,
        tymed: u32,
    }

    // ── 커스텀 데이터 오브젝트(CF_HDROP, 경로만, 해제는 드롭 소스가 놓는 순간) ──
    #[implement(IDataObject)]
    struct HdropData {
        base: PathBuf,
        items: Vec<DragItem>,
        asked: Arc<AtomicBool>,
    }

    impl IDataObject_Impl for HdropData_Impl {
        fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
            let fmt = unsafe { &*pformatetcin };

            // CF_HDROP 요청 → 캐시 폴더의 경로 목록(DROPFILES), 여기서 풀지 않는다(D3.15)
            if fmt.cfFormat == CF_HDROP && (fmt.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
                self.asked.store(true, Ordering::Relaxed);
                let paths = top_level_wide_paths(&self.base, &self.items);
                if paths.is_empty() {
                    return Err(Error::from(DV_E_FORMATETC));
                }
                let hglobal = unsafe { build_hdrop(&paths) }?;
                return Ok(STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: hglobal },
                    pUnkForRelease: ManuallyDrop::new(None),
                });
            }

            Err(Error::from(DV_E_FORMATETC))
        }

        fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> Result<()> {
            Err(Error::from(E_NOTIMPL))
        }

        fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
            let fmt = unsafe { &*pformatetc };
            if fmt.cfFormat == CF_HDROP && (fmt.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
                S_OK
            } else {
                S_FALSE
            }
        }

        fn GetCanonicalFormatEtc(
            &self,
            _pformatectin: *const FORMATETC,
            _pformatetcout: *mut FORMATETC,
        ) -> HRESULT {
            E_NOTIMPL
        }

        fn SetData(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *const STGMEDIUM,
            _frelease: BOOL,
        ) -> Result<()> {
            Err(Error::from(E_NOTIMPL))
        }

        fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
            if dwdirection != DATADIR_GET.0 as u32 {
                return Err(Error::from(E_NOTIMPL));
            }
            let specs = vec![FmtSpec {
                cf: CF_HDROP,
                tymed: TYMED_HGLOBAL.0 as u32,
            }];
            let en: IEnumFORMATETC = FormatEnum {
                specs,
                index: Cell::new(0),
            }
            .into();
            Ok(en)
        }

        fn DAdvise(
            &self,
            _pformatetc: *const FORMATETC,
            _advf: u32,
            _padvsink: windows_core::Ref<'_, IAdviseSink>,
        ) -> Result<u32> {
            Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
        }

        fn DUnadvise(&self, _dwconnection: u32) -> Result<()> {
            Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
        }

        fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
            Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
        }
    }

    // ── 포맷 열거자 ──
    #[implement(IEnumFORMATETC)]
    struct FormatEnum {
        specs: Vec<FmtSpec>,
        index: Cell<usize>,
    }

    impl IEnumFORMATETC_Impl for FormatEnum_Impl {
        fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
            let mut fetched = 0u32;
            let mut idx = self.index.get();
            while fetched < celt && idx < self.specs.len() {
                let spec = self.specs[idx];
                let fmt = FORMATETC {
                    cfFormat: spec.cf,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0 as u32,
                    lindex: -1,
                    tymed: spec.tymed,
                };
                unsafe { std::ptr::write(rgelt.add(fetched as usize), fmt) };
                idx += 1;
                fetched += 1;
            }
            self.index.set(idx);
            if !pceltfetched.is_null() {
                unsafe { *pceltfetched = fetched };
            }
            if fetched == celt {
                S_OK
            } else {
                S_FALSE
            }
        }

        fn Skip(&self, celt: u32) -> Result<()> {
            let target = self.index.get() + celt as usize;
            let clamped = target.min(self.specs.len());
            self.index.set(clamped);
            if target <= self.specs.len() {
                Ok(())
            } else {
                Err(Error::from(S_FALSE))
            }
        }

        fn Reset(&self) -> Result<()> {
            self.index.set(0);
            Ok(())
        }

        fn Clone(&self) -> Result<IEnumFORMATETC> {
            let en: IEnumFORMATETC = FormatEnum {
                specs: self.specs.clone(),
                index: Cell::new(self.index.get()),
            }
            .into();
            Ok(en)
        }
    }

    // ── 드래그 소스, 버튼을 놓는 순간 해제 후 드롭 ──
    #[implement(IDropSource)]
    struct DropSource {
        base: PathBuf,
        items: Vec<DragItem>,
        extract: RefCell<ExtractOnDrop>,
        effect: Cell<u32>,
    }

    impl IDropSource_Impl for DropSource_Impl {
        fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
            if fescapepressed.as_bool() {
                return DRAGDROP_S_CANCEL;
            }
            if (grfkeystate.0 & MK_LBUTTON) != 0 {
                return S_OK;
            }
            // 놓을 수 없는 자리 = 풀지 않는다
            if self.effect.get() == 0 {
                return DRAGDROP_S_CANCEL;
            }
            if all_cached(&self.base, &self.items) {
                return DRAGDROP_S_DROP;
            }
            unsafe {
                let _ = ReleaseCapture();
            }
            let Ok(mut extract) = self.extract.try_borrow_mut() else {
                return DRAGDROP_S_CANCEL;
            };
            if (extract)(&self.base) {
                DRAGDROP_S_DROP
            } else {
                DRAGDROP_S_CANCEL
            }
        }

        fn GiveFeedback(&self, dweffect: DROPEFFECT) -> HRESULT {
            self.effect.set(dweffect.0);
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    /// CF_HDROP 에 담을 최상위 경로 UTF-16. 항목별 선택 최상위 구해 중복 제거
    fn top_level_wide_paths(base: &Path, items: &[DragItem]) -> Vec<Vec<u16>> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for item in items {
            let inner = item.inner_path.as_str(); // "/" 정규화
            let rel = item.rel_name.replace('\\', "/");
            // 선택된 최상위 내부 경로 = inner 에서 rel 을 뗀 부모 + rel 의 첫 조각
            let parent = inner.strip_suffix(rel.as_str()).unwrap_or("");
            let first = rel.split('/').next().unwrap_or(rel.as_str());
            let top_inner = format!("{parent}{first}");
            if top_inner.is_empty() || !seen.insert(top_inner.clone()) {
                continue;
            }
            // 추출에서 건너뛴 항목은 CF_HDROP 에도 담지 않는다, 판정은 추출 쪽과 같은 함수로
            let Some(full) = crate::cache::inner_dest_path(&base, &top_inner) else {
                continue;
            };
            let wide: Vec<u16> = full.as_os_str().encode_wide().collect();
            out.push(wide);
        }
        out
    }

    /// DROPFILES + 이중 널 종료 경로 목록(HGLOBAL), paths = 널 종료 없는 UTF-16
    unsafe fn build_hdrop(paths: &[Vec<u16>]) -> Result<HGLOBAL> {
        let header = std::mem::size_of::<DROPFILES>();
        let mut wide_count = 0usize;
        for p in paths {
            wide_count += p.len() + 1; // 경로 + 널
        }
        wide_count += 1; // 이중 널 종료
        let total = header + wide_count * 2;

        let hglobal = GlobalAlloc(GHND, total)?;
        let base = GlobalLock(hglobal) as *mut u8;
        if base.is_null() {
            return Err(Error::from(E_OUTOFMEMORY));
        }

        let df = DROPFILES {
            pFiles: header as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        std::ptr::write(base as *mut DROPFILES, df);

        let mut w = base.add(header) as *mut u16;
        for p in paths {
            for &c in p {
                std::ptr::write(w, c);
                w = w.add(1);
            }
            std::ptr::write(w, 0);
            w = w.add(1);
        }
        std::ptr::write(w, 0); // 이중 널 종료

        let _ = GlobalUnlock(hglobal);
        Ok(hglobal)
    }

    /// 테스트용 드래그 소스(DoDragDrop 없이 판정만)
    #[cfg(test)]
    pub fn test_source(base: PathBuf, items: Vec<DragItem>, extract: ExtractOnDrop) -> IDropSource {
        DropSource { base, items, extract: RefCell::new(extract), effect: Cell::new(0) }.into()
    }

    pub fn run(base: PathBuf, items: Vec<DragItem>, extract: ExtractOnDrop) -> DragOutcome {
        let asked = Arc::new(AtomicBool::new(false));
        let hr;
        let mut effect = DROPEFFECT::default();
        unsafe {
            let _ = OleInitialize(None);

            let data: IDataObject = HdropData { base: base.clone(), items: items.clone(), asked: asked.clone() }.into();
            let source: IDropSource =
                DropSource { base, items, extract: RefCell::new(extract), effect: Cell::new(0) }.into();
            // 아카이브에서 꺼내는 동작 → 복사(Copy)만 허용
            hr = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        }
        DragOutcome { hr: hr.0, effect: effect.0, asked: asked.load(Ordering::Relaxed) }
    }
}

/// 놓는 순간 판정(드래그 소스 직접 호출) + 실제 해제 자리, 마우스 없이 (D3.15)
#[cfg(all(test, windows))]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use windows::Win32::System::Ole::{IDropSource, DROPEFFECT, DROPEFFECT_COPY};
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;

    use super::imp::test_source;
    use super::{all_cached, resolve_items, DragItem};

    const DROP: i32 = 0x0004_0100;
    const CANCEL: i32 = 0x0004_0101;
    const MK_LBUTTON: u32 = 0x0001;

    fn root(tag: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("zm_drag_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&r);
        std::fs::create_dir_all(&r).unwrap();
        r
    }

    fn item(inner: &str) -> DragItem {
        DragItem { rel_name: inner.replace('/', "\\"), inner_path: inner.to_string() }
    }

    /// 해제 대역, 부른 횟수를 세고 items 를 base 아래에 만든다(ok = false 면 실패)
    fn source(base: &Path, items: Vec<DragItem>, ok: bool) -> (IDropSource, Rc<Cell<u32>>) {
        let calls = Rc::new(Cell::new(0));
        let c = calls.clone();
        let made = items.clone();
        let extract = Box::new(move |b: &Path| {
            c.set(c.get() + 1);
            if ok {
                for i in &made {
                    let p = crate::cache::inner_dest_path(b, &i.inner_path).unwrap();
                    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                    std::fs::write(p, "x").unwrap();
                }
            }
            ok
        });
        (test_source(base.to_path_buf(), items, extract), calls)
    }

    fn release(src: &IDropSource, effect: DROPEFFECT, esc: bool) -> i32 {
        unsafe {
            let _ = src.GiveFeedback(effect);
            src.QueryContinueDrag(esc, MODIFIERKEYS_FLAGS(0)).0
        }
    }

    #[test]
    fn 놓는_순간에만_푼다() {
        let base = root("gate");
        let items = vec![item("a/b.txt")];

        // 버튼을 누른 채 = 계속, 풀지 않음
        let (src, calls) = source(&base, items.clone(), true);
        let hr = unsafe {
            let _ = src.GiveFeedback(DROPEFFECT_COPY);
            src.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(MK_LBUTTON)).0
        };
        assert_eq!((hr, calls.get()), (0, 0), "끄는 중에 풀었다");

        // ESC, 놓을 수 없는 자리 = 취소, 풀지 않음
        assert_eq!(release(&src, DROPEFFECT_COPY, true), CANCEL);
        assert_eq!(release(&src, DROPEFFECT(0), false), CANCEL);
        assert_eq!(calls.get(), 0, "취소인데 풀었다");

        // 실패 = 드롭 취소
        let (bad, bad_calls) = source(&base, items.clone(), false);
        assert_eq!(release(&bad, DROPEFFECT_COPY, false), CANCEL, "해제 실패인데 드롭했다");
        assert_eq!(bad_calls.get(), 1);

        // 놓음 = 한 번 풀고 드롭
        assert_eq!(release(&src, DROPEFFECT_COPY, false), DROP);
        assert_eq!(calls.get(), 1);
        assert!(all_cached(&base, &items));

        // 이미 풀림 = 다시 풀지 않고 드롭
        let (again, again_calls) = source(&base, items, true);
        assert_eq!(release(&again, DROPEFFECT_COPY, false), DROP);
        assert_eq!(again_calls.get(), 0, "이미 풀린 것을 다시 풀었다");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 드래그 해제(한 번에, 경로 유지) 산출물 = 탐색기에 넘길 경로와 같은 자리
    #[test]
    fn 드래그_해제는_넘길_경로에_만든다() {
        let r = root("real");
        let src = r.join("src");
        for d in 0..3 {
            let dir = src.join("문서").join(format!("폴더{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..20 {
                std::fs::write(dir.join(format!("파일{i}.txt")), format!("{d}-{i}").repeat(100)).unwrap();
            }
        }
        std::fs::write(src.join("밖.txt"), "out").unwrap();
        let archive = r.join("솔리드.7z");
        let exe = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries").join("7z.exe");
        let st = std::process::Command::new(exe)
            .args(["a", "-bso0", "-ms=on"])
            .arg(&archive)
            .arg("문서")
            .arg("밖.txt")
            .current_dir(&src)
            .status()
            .unwrap();
        assert!(st.success());
        let archive = archive.to_string_lossy().to_string();

        let entries = zipmania_archive::Router::new(crate::paths::sevenzip_dll_file().unwrap())
            .for_archive(&archive)
            .list(&archive, None)
            .unwrap();
        let selected = vec!["문서/폴더1".to_string()];
        let items = resolve_items(&entries, &selected);
        assert_eq!(items.len(), 20);
        let base = r.join("cache");
        assert!(!all_cached(&base, &items));

        let hwnd = 0x7A11isize;
        let (id, _cancel) =
            crate::ops::extract_for_drag(hwnd, archive.clone(), base.to_string_lossy().to_string(), selected).unwrap();
        let status = loop {
            let done = crate::jobs::take(hwnd).into_iter().find_map(|ev| match ev {
                crate::jobs::JobEvent::Done(d) if d.job_id == id => Some(d.status),
                crate::jobs::JobEvent::Error(e) if e.job_id == id => Some(format!("error {}", e.code)),
                _ => None,
            });
            if let Some(s) = done {
                break s;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(status, "ok");
        assert!(all_cached(&base, &items), "넘길 경로에 파일이 없다");
        assert!(!base.join("밖.txt").exists(), "고르지 않은 항목까지 풀었다");
        let one = crate::cache::inner_dest_path(&base, "문서/폴더1/파일3.txt").unwrap();
        assert_eq!(std::fs::read_to_string(one).unwrap(), "1-3".repeat(100));
        let _ = std::fs::remove_dir_all(&r);
    }
}
