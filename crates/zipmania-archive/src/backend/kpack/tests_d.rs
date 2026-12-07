//! zip 시험 — Unzip 이 못 여는 zip(분할 .zip.001, .z01, 손상), 확장자 미상 zip(암호, 옛 이름)을 7z.dll 없이 KPack zip 이 읽는지 (D3.36)

use super::arch::{open, Opened};
use super::tests_b::cross;
use super::tests_sz::{no_cancel, opts, status, text, z, Tmp};
use super::*;
use crate::backend::unzip::{self, Unzip};

fn put_src(t: &Tmp) {
    for (k, v) in [("a.txt", b"zip-data".to_vec()), ("sub/b.bin", text(300_000, 4)), ("한글/문서.txt", "안녕".as_bytes().to_vec())] {
        let p = t.0.join("src").join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v).unwrap();
    }
}

/// 저장 방식 zip, span = 조각 크기(분할 .z01, 데이터 안에서만 자름), flags = 범용 비트(0x800 UTF-8)
fn store_zip(files: &[(Vec<u8>, Vec<u8>)], flags: u16, span: Option<usize>) -> Vec<Vec<u8>> {
    fn le16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn le32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    let mut parts = Vec::new();
    let mut out = Vec::new();
    if span.is_some() {
        le32(&mut out, 0x0807_4B50);
    }
    let mut at = Vec::new();
    for (name, data) in files {
        at.push((parts.len() as u16, out.len() as u32));
        le32(&mut out, 0x0403_4B50);
        le16(&mut out, 20);
        le16(&mut out, flags);
        le16(&mut out, 0);
        le32(&mut out, 0x5A21_6000);
        le32(&mut out, crc32fast::hash(data));
        le32(&mut out, data.len() as u32);
        le32(&mut out, data.len() as u32);
        le16(&mut out, name.len() as u16);
        le16(&mut out, 0);
        out.extend_from_slice(name);
        let mut d = &data[..];
        while let Some(s) = span {
            if out.len() + d.len() <= s || d.is_empty() {
                break;
            }
            let k = s.saturating_sub(out.len()).max(1).min(d.len());
            out.extend_from_slice(&d[..k]);
            d = &d[k..];
            if !d.is_empty() {
                parts.push(std::mem::take(&mut out));
            }
        }
        out.extend_from_slice(d);
    }
    if span.is_some() && !out.is_empty() {
        parts.push(std::mem::take(&mut out));
    }
    let disk = parts.len() as u16;
    let cd_off = out.len() as u32;
    let mut cd = Vec::new();
    for ((name, data), &(d, off)) in files.iter().zip(&at) {
        le32(&mut cd, 0x0201_4B50);
        le16(&mut cd, 20);
        le16(&mut cd, 20);
        le16(&mut cd, flags);
        le16(&mut cd, 0);
        le32(&mut cd, 0x5A21_6000);
        le32(&mut cd, crc32fast::hash(data));
        le32(&mut cd, data.len() as u32);
        le32(&mut cd, data.len() as u32);
        le16(&mut cd, name.len() as u16);
        le16(&mut cd, 0);
        le16(&mut cd, 0);
        le16(&mut cd, d);
        le16(&mut cd, 0);
        le32(&mut cd, 0x20);
        le32(&mut cd, off);
        cd.extend_from_slice(name);
    }
    out.extend_from_slice(&cd);
    le32(&mut out, 0x0605_4B50);
    le16(&mut out, disk);
    le16(&mut out, disk);
    le16(&mut out, files.len() as u16);
    le16(&mut out, files.len() as u16);
    le32(&mut out, cd.len() as u32);
    le32(&mut out, cd_off);
    le16(&mut out, 0);
    parts.push(out);
    parts
}

#[test]
fn 분할_zip_을_7z_dll_과_같게_읽는다() {
    let t = Tmp::new("d_split");
    put_src(&t);
    // .zip.001 = 통짜를 자른 볼륨
    z(&t, &["a", "-y", "-tzip", "-mx0", "-v40k", "v.zip", "src"]);
    assert!(t.0.join("v.zip.002").is_file());
    assert!(cross(&t, &t.s("v.zip.001"), None) >= 3);

    // .z01 = 디스크 번호가 든 분할
    let files: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (b"a.txt".to_vec(), b"spanned".to_vec()),
        (b"sub/b.bin".to_vec(), text(200_000, 7)),
        ("한글.txt".as_bytes().to_vec(), "가나다".as_bytes().to_vec()),
    ];
    let parts = store_zip(&files, 0x800, Some(60_000));
    assert!(parts.len() >= 3, "조각 {}", parts.len());
    let n = parts.len();
    for (i, p) in parts.iter().enumerate() {
        let name = if i + 1 == n { "x.zip".to_string() } else { format!("x.z{:02}", i + 1) };
        std::fs::write(t.0.join(name), p).unwrap();
    }
    let x = t.s("x.zip");
    assert!(matches!(unzip::open(&x), Ok(unzip::Opened::Delegate(_))), "Unzip 이 분할을 열었다");
    let u = Unzip::with_fallback(Box::new(Kpack::new()));
    assert_eq!(u.list(&x, None).unwrap().len(), 3);
    let d = t.s("o_x");
    assert_eq!(status(&u.extract(&opts(&x, &d, None), &mut |_| {}, no_cancel())), "ok");
    for (k, v) in &files {
        assert_eq!(&std::fs::read(t.0.join("o_x").join(String::from_utf8(k.clone()).unwrap())).unwrap(), v);
    }
    // 7z.dll 백엔드 = 볼륨 콜백 없음, .z01 분할을 못 엶 (D3.36)
    assert!(super::tests_sz::sz().list(&x, None).is_err());
}

#[test]
fn 손상_zip_은_7z_dll_없이_로컬_머리로_읽는다() {
    let t = Tmp::new("d_cut");
    put_src(&t);
    z(&t, &["a", "-y", "-tzip", "c.zip", "src"]);
    let whole = Unzip::new().list(&t.s("c.zip"), None).unwrap().len();
    let b = std::fs::read(t.0.join("c.zip")).unwrap();
    std::fs::write(t.0.join("c.zip"), &b[..b.len() - 30]).unwrap();
    let c = t.s("c.zip");
    assert!(matches!(unzip::open(&c), Ok(unzip::Opened::Delegate(_))), "Unzip 이 끝 레코드 없는 zip 을 열었다");
    let u = Unzip::with_fallback(Box::new(Kpack::new()));
    assert_eq!(u.list(&c, None).unwrap().len(), whole);
    let d = t.s("o_c");
    assert_eq!(status(&u.extract(&opts(&c, &d, None), &mut |_| {}, no_cancel())), "ok");
    assert_eq!(std::fs::read(t.0.join("o_c/src/sub/b.bin")).unwrap(), text(300_000, 4));
    assert_eq!(u.read_entry_to_memory(&c, "src/한글/문서.txt", None).unwrap(), "안녕".as_bytes());
}

#[test]
fn 확장자_없는_zip_도_암호와_옛_이름까지_읽는다() {
    let t = Tmp::new("d_noext");
    put_src(&t);
    z(&t, &["a", "-y", "-tzip", "-psecret", "zc.zip", "src"]);
    z(&t, &["a", "-y", "-tzip", "-psecret", "-mem=AES256", "za.zip", "src"]);
    std::fs::rename(t.0.join("zc.zip"), t.0.join("zc")).unwrap();
    std::fs::rename(t.0.join("za.zip"), t.0.join("za")).unwrap();
    for f in ["zc", "za"] {
        let arc = t.s(f);
        assert!(matches!(open(&arc, None), Ok(Opened::Mine(_))), "{f}");
        cross(&t, &arc, Some("secret"));
        let dest = t.s(&format!("p_{f}"));
        let code = |pw| match Kpack::new().extract(&opts(&arc, &dest, pw), &mut |_| {}, no_cancel()) {
            ExtractResult::Failed(e) => e.code,
            ExtractResult::Done { status, .. } => status.to_string(),
        };
        assert_eq!(code(None), "password_required", "{f}");
        assert_eq!(code(Some("wrong")), "wrong_password", "{f}");
    }

    // 옛 이름(CP949, UTF-8 표시 없음) = 판별, 인코딩 선택 대상
    let cp = |s: &str| crate::names::NameEnc::Cp949.encode(s).unwrap();
    let legacy = store_zip(&[(cp("한글문서.txt"), b"x".to_vec()), (cp("폴더/사진.jpg"), b"y".to_vec())], 0, None).remove(0);
    std::fs::write(t.0.join("legacy"), legacy).unwrap();
    let arc = t.s("legacy");
    let names: Vec<String> = Kpack::new().list(&arc, None).unwrap().into_iter().map(|e| e.path).collect();
    assert_eq!(names, ["한글문서.txt", "폴더/사진.jpg"]);
    assert_eq!(crate::backend::name_encoding(&arc), Some(crate::names::NameEnc::Cp949));

    // CP949 비밀번호(국산 압축기) = 후보로 풂
    use std::io::Write;
    use zip::unstable::write::FileOptionsExt;
    const PW: &str = "한글비번";
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(t.0.join("pwcp")).unwrap());
        let o = zip::write::SimpleFileOptions::default().with_deprecated_encryption(&cp(PW)).unwrap();
        w.start_file("a.txt", o).unwrap();
        w.write_all(b"cp949 password body").unwrap();
        w.finish().unwrap();
    }
    assert_eq!(Kpack::new().read_entry_to_memory(&t.s("pwcp"), "a.txt", Some(PW)).unwrap(), b"cp949 password body");
}

#[test]
fn 라우터의_zip_은_7z_dll_에_닿지_않는다() {
    // Unzip 폴백 = Kpack, Kpack 은 zip 을 위임하지 않음
    let t = Tmp::new("d_router");
    put_src(&t);
    z(&t, &["a", "-y", "-tzip", "-v40k", "r.zip", "src"]);
    let arc = t.s("r.zip.001");
    let r = crate::backend::Router::new(super::tests_sz::bin(crate::backend::sevenzip::ffi::LIB_FILE));
    assert_eq!(r.for_archive(&arc).id(), "kpack");
    assert!(matches!(open(&arc, None), Ok(Opened::Mine(_))));
    let d = t.s("o_r");
    assert_eq!(status(&r.for_archive(&arc).extract(&opts(&arc, &d, None), &mut |_| {}, no_cancel())), "ok");
    assert_eq!(std::fs::read(t.0.join("o_r/src/sub/b.bin")).unwrap(), text(300_000, 4));
}
