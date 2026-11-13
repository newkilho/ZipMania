//! 7z 엔진 로드 + CreateObject + GUID/CLSID, OS 차이(문자 폭, BSTR, 로드)의 유일한 자리 (D3.22)
//! Windows: 번들 7z.dll → 절대경로 LoadLibraryExW(LOAD_WITH_ALTERED_SEARCH_PATH) + GetProcAddress
//! macOS: 번들 7z.so → dlopen + dlsym, BSTR/VARIANT 정리도 7z.so 의 함수

use std::ffi::c_void;
use std::path::Path;

use windows_core::{Interface, GUID, HRESULT};

use super::com::{IInArchive, IOutArchive};
use crate::error::{ZipManiaError, SevenZipError};

/// OLECHAR, Windows = UTF-16, macOS = wchar_t(UTF-32) (D3.22)
#[cfg(windows)]
pub type WChar = u16;
#[cfg(target_os = "macos")]
pub type WChar = u32;

/// 번들 엔진 파일 이름
#[cfg(windows)]
pub const LIB_FILE: &str = "7z.dll";
#[cfg(target_os = "macos")]
pub const LIB_FILE: &str = "7z.so";

/// 픽스처, 교차검증용 콘솔 7-Zip(배포 미포함)
#[cfg(all(test, windows))]
pub const EXE_FILE: &str = "7z.exe";
#[cfg(all(test, target_os = "macos"))]
pub const EXE_FILE: &str = "7zz";

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}
#[cfg(windows)]
const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

#[cfg(target_os = "macos")]
extern "C" {
    fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
}
#[cfg(target_os = "macos")]
const RTLD_NOW: i32 = 0x2;
#[cfg(target_os = "macos")]
const RTLD_LOCAL: i32 = 0x4;

// 파일 버전 리소스 조회(version.dll)
#[cfg(windows)]
#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(filename: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
        filename: *const u16,
        handle: u32,
        len: u32,
        data: *mut c_void,
    ) -> i32;
    fn VerQueryValueW(
        block: *const c_void,
        sub_block: *const u16,
        buffer: *mut *mut c_void,
        len: *mut u32,
    ) -> i32;
}

type CreateObjectFn =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// 포맷 핸들러 CLSID = {23170F69-40C1-278A-1000-000110<XX>0000}, XX = 포맷 id, bit 16-23
pub fn clsid_format(id: u8) -> GUID {
    GUID::from_u128(0x23170F69_40C1_278A_1000_000110000000 | ((id as u128) << 16))
}

/// 문자열 → 널 종료 OLECHAR
#[cfg(windows)]
pub fn to_wide_nul(s: &str) -> Vec<WChar> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
#[cfg(target_os = "macos")]
pub fn to_wide_nul(s: &str) -> Vec<WChar> {
    s.chars().map(|c| c as u32).chain(std::iter::once(0)).collect()
}

/// 널 종료 OLECHAR 포인터 → String, 널 = 빈 문자열
pub unsafe fn from_wide_ptr(ptr: *const WChar) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    #[cfg(windows)]
    {
        String::from_utf16_lossy(slice)
    }
    #[cfg(target_os = "macos")]
    {
        slice.iter().map(|&c| char::from_u32(c).unwrap_or('\u{FFFD}')).collect()
    }
}

/// 문자열 → BSTR, 소유권 = 7z 쪽(SysFreeString/VariantClear 로 정리)
#[cfg(windows)]
pub fn alloc_bstr(s: &str) -> *const WChar {
    windows_core::BSTR::from(s).into_raw()
}
#[cfg(target_os = "macos")]
pub fn alloc_bstr(s: &str) -> *const WChar {
    let Some(api) = MAC_API.get() else { return std::ptr::null() };
    let wide = to_wide_nul(s);
    unsafe { (api.sys_alloc_string_len)(wide.as_ptr(), (wide.len() - 1) as u32) }
}

/// PROPVARIANT 정리(BSTR 해제 포함)
#[cfg(target_os = "macos")]
pub unsafe fn variant_clear(p: *mut c_void) {
    if let Some(api) = MAC_API.get() {
        let _ = (api.variant_clear)(p);
    }
}

/// 7z.so 의 BSTR/VARIANT 함수, 7z 와 같은 할당기 필수 (D3.22)
#[cfg(target_os = "macos")]
struct MacApi {
    sys_alloc_string_len: unsafe extern "C" fn(*const WChar, u32) -> *const WChar,
    variant_clear: unsafe extern "C" fn(*mut c_void) -> HRESULT,
}
#[cfg(target_os = "macos")]
static MAC_API: std::sync::OnceLock<MacApi> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
type GetModulePropFn = unsafe extern "C" fn(u32, *mut c_void) -> HRESULT;

/// 7z.so 의 모듈 속성(UI4) 조회, 0 = IUnknown 인터페이스 형식, 1 = 버전
#[cfg(target_os = "macos")]
unsafe fn module_prop(module: *mut c_void, id: u32) -> Option<u32> {
    let f = dlsym(module, c"GetModuleProp".as_ptr());
    if f.is_null() {
        return None;
    }
    let f: GetModulePropFn = std::mem::transmute(f);
    let mut pv = super::prop::PropVariant::empty();
    if f(id, pv.as_mut_ptr()).0 != 0 {
        return None;
    }
    pv.as_u32()
}

/// 7z.so 열기, 실패 = 널
#[cfg(target_os = "macos")]
fn open_module(path: &Path) -> *mut c_void {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return std::ptr::null_mut();
    };
    unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) }
}

/// 로드된 7z.dll 핸들 + CreateObject 팩토리, FreeLibrary 없이 앱 수명 동안 유지
/// 원시 포인터 보유 → 스레드 간 이동 금지, 생성 스레드 전용
pub struct Dll {
    create_object: CreateObjectFn,
    _module: *mut c_void,
}

impl Dll {
    /// 절대경로의 7z.so 로드, IUnknown 에 가상 소멸자 있는 빌드 = 거부 (D3.22)
    #[cfg(target_os = "macos")]
    pub fn load(path: &Path) -> Result<Dll, ZipManiaError> {
        let module = open_module(path);
        if module.is_null() {
            return Err(SevenZipError::Load(format!("7z.so 로드 실패: {}", path.display())).into());
        }
        unsafe {
            if module_prop(module, 0) != Some(0) {
                return Err(SevenZipError::Load(
                    "7z.so 의 COM 형식이 다릅니다(가상 소멸자 빌드)".into(),
                )
                .into());
            }
            let proc = dlsym(module, c"CreateObject".as_ptr());
            let alloc = dlsym(module, c"SysAllocStringLen".as_ptr());
            let clear = dlsym(module, c"VariantClear".as_ptr());
            if proc.is_null() || alloc.is_null() || clear.is_null() {
                return Err(
                    SevenZipError::Load("7z.so 에서 필요한 심볼을 찾지 못했습니다".into()).into(),
                );
            }
            let _ = MAC_API.set(MacApi {
                sys_alloc_string_len: std::mem::transmute(alloc),
                variant_clear: std::mem::transmute(clear),
            });
            Ok(Dll { create_object: std::mem::transmute(proc), _module: module })
        }
    }

    /// 절대경로의 7z.dll 로드
    #[cfg(windows)]
    pub fn load(path: &Path) -> Result<Dll, ZipManiaError> {
        let wide = to_wide_nul(&path.to_string_lossy());
        unsafe {
            let module =
                LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
            if module.is_null() {
                return Err(SevenZipError::Load(format!(
                    "7z.dll 로드 실패: {}",
                    path.display()
                ))
                .into());
            }
            let proc = GetProcAddress(module, b"CreateObject\0".as_ptr());
            if proc.is_null() {
                return Err(
                    SevenZipError::Load("CreateObject 심볼을 찾지 못했습니다".into()).into(),
                );
            }
            let create_object: CreateObjectFn = std::mem::transmute(proc);
            Ok(Dll {
                create_object,
                _module: module,
            })
        }
    }

    /// 포맷 id → 읽기 아카이브 객체 생성
    pub fn create_in_archive(&self, format_id: u8) -> Result<IInArchive, ZipManiaError> {
        let clsid = clsid_format(format_id);
        let mut raw: *mut c_void = std::ptr::null_mut();
        unsafe {
            let hr = (self.create_object)(&clsid, &IInArchive::IID, &mut raw);
            if hr.0 != 0 || raw.is_null() {
                return Err(ZipManiaError::new(
                    "unsupported",
                    "이 포맷의 읽기 핸들러를 만들지 못했습니다.",
                ));
            }
            Ok(IInArchive::from_raw(raw))
        }
    }

    /// 포맷 id → 쓰기 아카이브 객체 생성
    pub fn create_out_archive(&self, format_id: u8) -> Result<IOutArchive, ZipManiaError> {
        let clsid = clsid_format(format_id);
        let mut raw: *mut c_void = std::ptr::null_mut();
        unsafe {
            let hr = (self.create_object)(&clsid, &IOutArchive::IID, &mut raw);
            if hr.0 != 0 || raw.is_null() {
                return Err(ZipManiaError::new(
                    "unsupported",
                    "이 포맷의 쓰기 핸들러를 만들지 못했습니다.",
                ));
            }
            Ok(IOutArchive::from_raw(raw))
        }
    }
}

/// 7z.so 모듈 버전 → 7-Zip <major>.<minor> (x64|arm64) 문자열, 조회 실패 시 None
#[cfg(target_os = "macos")]
pub fn dll_version_string(path: &Path) -> Option<String> {
    let module = open_module(path);
    if module.is_null() {
        return None;
    }
    let v = unsafe { module_prop(module, 1)? };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    Some(format!("7-Zip {}.{:02} ({arch})", v >> 16, v & 0xFFFF))
}

/// 7z.dll 버전 리소스 → 7-Zip <major>.<minor> (x64) 문자열, 조회 실패 시 None
#[cfg(windows)]
pub fn dll_version_string(path: &Path) -> Option<String> {
    let wide = to_wide_nul(&path.to_string_lossy());
    unsafe {
        let mut handle: u32 = 0;
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        // \ 서브블록 → VS_FIXEDFILEINFO
        let sub = to_wide_nul("\\");
        let mut value: *mut c_void = std::ptr::null_mut();
        let mut len: u32 = 0;
        if VerQueryValueW(
            buf.as_ptr() as *const c_void,
            sub.as_ptr(),
            &mut value,
            &mut len,
        ) == 0
            || value.is_null()
        {
            return None;
        }
        // dwFileVersionMS = 오프셋 8. 상위16 = major, 하위16 = minor
        let ffi = value as *const u32;
        let ms = *ffi.add(2);
        let major = ms >> 16;
        let minor = ms & 0xFFFF;
        Some(format!("7-Zip {major}.{minor:02} (x64)"))
    }
}
