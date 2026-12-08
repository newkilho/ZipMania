//! 그 밖 형식 시험 — rar, cab, wim, msi, chm, cpio, deb, lzh, arj 를 7z.exe 와 같게 읽는지 (D3.33)

use super::arch::{open, Opened};
use super::tests_sz::{no_cancel, opts, shape, status, sz, text, z, Tmp};
use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

/// KPack rar 표본 폴더(rarfile, 비밀번호 password)
fn rar_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../Component/Rust/KPack/crates/kpack-rar/tests/data/rarfile")
}

/// 폴더 내용, 폴더 = None
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(base: &Path, d: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let k = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                out.insert(k, None);
                walk(base, &p, out);
            } else {
                out.insert(k, Some(std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.is_dir() {
        walk(root, root, &mut out);
    }
    out
}

/// 우리 목록, 해제, 검사 = 7z.exe 와 같음, 반환 = 항목 수
pub(super) fn cross(t: &Tmp, arc: &str, pw: Option<&str>) -> usize {
    let name = Path::new(arc).file_name().unwrap().to_string_lossy().into_owned();
    if let Ok(Opened::Refused(why)) = open(arc, pw) {
        panic!("{name}: 못 엶 ({why})");
    }
    let ours = Kpack::new().list(arc, pw).unwrap();
    let theirs = sz().list(arc, pw).unwrap();
    assert_eq!(shape(&ours), shape(&theirs), "{name}");
    let mut om: Vec<_> = ours.iter().map(|e| (e.path.clone(), e.modified.clone())).collect();
    let mut tm: Vec<_> = theirs.iter().map(|e| (e.path.replace('\\', "/"), e.modified.clone())).collect();
    om.sort();
    tm.sort();
    assert_eq!(om, tm, "{name} 시각");
    let dk = t.s(&format!("k_{name}"));
    let ds = t.s(&format!("s_{name}"));
    assert_eq!(status(&Kpack::new().extract(&opts(arc, &dk, pw), &mut |_| {}, no_cancel())), "ok", "{name}");
    let _ = sz().extract(&opts(arc, &ds, pw), &mut |_| {}, no_cancel());
    let (a, b) = (tree(Path::new(&dk)), tree(Path::new(&ds)));
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>(), "{name} 해제 목록");
    for (k, v) in &a {
        assert!(*v == b[k], "{name} {k}: 내용 다름");
    }
    let rep = Kpack::new().test_report(arc, pw, &mut |_| {}, no_cancel()).unwrap();
    assert!(rep.len() == ours.len() && rep.iter().all(|r| r.ok), "{name} 검사");
    ours.len()
}

fn cp949(s: &str) -> Vec<u8> {
    crate::names::NameEnc::Cp949.encode(s).unwrap()
}

#[test]
fn rar_를_7z_와_같게_읽는다() {
    let t = Tmp::new("b_rar");
    let d = rar_dir();
    for f in ["rar3-subdirs.rar", "rar5-subdirs.rar", "rar3-solid.rar", "rar5-solid.rar", "rar5-times.rar", "rar5-crc.rar", "rar5-blake.rar"] {
        cross(&t, &d.join(f).to_string_lossy(), None);
    }
    for f in ["rar5-psw.rar", "rar3-comment-psw.rar", "rar5-hpsw.rar", "rar3-comment-hpsw.rar"] {
        cross(&t, &d.join(f).to_string_lossy(), Some("password"));
    }    // RAR3 유니코드 이름 = unrar 와 같음, 7-Zip 은 깨뜨림
    let names: Vec<String> = Kpack::new().list(&d.join("unicode.rar").to_string_lossy(), None).unwrap().into_iter().map(|e| e.path).collect();
    assert!(names.contains(&"уииоотивл.txt".to_string()), "{names:?}");
}

#[test]
fn rar_암호와_볼륨() {
    let t = Tmp::new("b_rarpw");
    let d = rar_dir();
    let k = Kpack::new();
    let code = |r: ExtractResult| match r {
        ExtractResult::Failed(e) => e.code,
        ExtractResult::Done { status, .. } => status.to_string(),
    };
    let psw = d.join("rar5-psw.rar").to_string_lossy().into_owned();
    let dest = t.s("o");
    assert_eq!(code(k.extract(&opts(&psw, &dest, None), &mut |_| {}, no_cancel())), "password_required");
    assert_eq!(code(k.extract(&opts(&psw, &dest, Some("틀림")), &mut |_| {}, no_cancel())), "wrong_password");
    let hpsw = d.join("rar5-hpsw.rar").to_string_lossy().into_owned();
    assert_eq!(k.list(&hpsw, None).unwrap_err().code, "password_required");
    assert_eq!(k.list(&hpsw, Some("틀림")).unwrap_err().code, "wrong_password");
    // 볼륨 = 같은 폴더의 다음 조각까지, 가운데 조각으로 열어도 첫 조각부터
    for f in ["rar5-vols.part1.rar", "rar3-vols.part1.rar", "rar3-vols.part2.rar", "rar3-old.rar", "rar3-old.r00"] {
        let arc = d.join(f).to_string_lossy().into_owned();
        let dest = t.s(&format!("v_{f}"));
        assert_eq!(code(k.extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel())), "ok", "{f}");
        let rep = k.test_report(&arc, None, &mut |_| {}, no_cancel()).unwrap();
        assert!(!rep.is_empty() && rep.iter().all(|r| r.ok), "{f}");
    }
}

#[test]
fn rar_001_조각도_한_파일처럼_읽는다() {
    let t = Tmp::new("b_rar001");
    let d = rar_dir();
    let k = Kpack::new();
    for (f, pw) in [("rar5-solid.rar", None), ("rar3-subdirs.rar", None), ("rar5-psw.rar", Some("password"))] {
        let bytes = std::fs::read(d.join(f)).unwrap();
        let cut = [bytes.len() / 3, bytes.len() * 2 / 3];
        for (i, b) in [&bytes[..cut[0]], &bytes[cut[0]..cut[1]], &bytes[cut[1]..]].iter().enumerate() {
            std::fs::write(t.0.join(format!("{f}.{:03}", i + 1)), b).unwrap();
        }
        let whole = d.join(f).to_string_lossy().into_owned();
        let x = t.s(&format!("{f}.001"));
        assert!(matches!(open(&x, pw), Ok(Opened::Mine(_))), "{f}: 위임됨");
        assert_eq!(shape(&k.list(&x, pw).unwrap()), shape(&k.list(&whole, pw).unwrap()), "{f}");
        let (da, db) = (t.s(&format!("a_{f}")), t.s(&format!("b_{f}")));
        assert_eq!(status(&k.extract(&opts(&x, &da, pw), &mut |_| {}, no_cancel())), "ok", "{f}");
        assert_eq!(status(&k.extract(&opts(&whole, &db, pw), &mut |_| {}, no_cancel())), "ok", "{f}");
        assert_eq!(tree(Path::new(&da)), tree(Path::new(&db)), "{f}");
        let rep = k.test_report(&x, pw, &mut |_| {}, no_cancel()).unwrap();
        assert!(!rep.is_empty() && rep.iter().all(|r| r.ok), "{f} 검사");
    }
    let x = t.s("rar5-psw.rar.001");
    let code = |r: ExtractResult| match r {
        ExtractResult::Failed(e) => e.code,
        ExtractResult::Done { status, .. } => status.to_string(),
    };
    assert_eq!(code(k.extract(&opts(&x, &t.s("np"), None), &mut |_| {}, no_cancel())), "password_required");
    assert_eq!(code(k.extract(&opts(&x, &t.s("wp"), Some("틀림")), &mut |_| {}, no_cancel())), "wrong_password");
}

/// 한글, 하위 폴더, 빈 파일, 압축되는 큰 파일
fn files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("a.txt".into(), b"hello zipmania".to_vec()),
        ("sub/b.bin".into(), text(200_000, 7)),
        ("sub/빈.dat".into(), Vec::new()),
        ("한글/문서.txt".into(), "안녕하세요".as_bytes().to_vec()),
    ]
}

fn put(t: &Tmp, dir: &str, fs: &[(String, Vec<u8>)]) {
    for (k, v) in fs {
        let p = t.0.join(dir).join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v).unwrap();
    }
}

#[test]
fn cab_wim_msi_를_7z_와_같게_읽는다() {
    let t = Tmp::new("b_ms");
    let fs = files();
    put(&t, "src", &fs);
    z(&t, &["a", "-y", "-twim", "x.wim", "src"]);
    cross(&t, &t.s("x.wim"), None);
    // makecab, Windows Installer = Windows 만
    if !cfg!(windows) {
        return;
    }
    // cab, ddf 는 ANSI(CP949) = 옛 이름
    for ty in ["MSZIP", "LZX"] {
        let mut ddf = format!(".Set CabinetNameTemplate={ty}.cab\r\n.Set DiskDirectoryTemplate=.\r\n.Set CompressionType={ty}\r\n.Set MaxDiskSize=0\r\n.Set UniqueFiles=off\r\n").into_bytes();
        for (k, _) in &fs {
            let w = k.replace('/', "\\");
            ddf.extend_from_slice(&cp949(&format!("\"src\\{w}\" \"{w}\"\r\n")));
        }
        std::fs::write(t.0.join("x.ddf"), ddf).unwrap();
        let o = Command::new("makecab.exe").args(["/F", "x.ddf"]).current_dir(&t.0).output().unwrap();
        assert!(o.status.success(), "makecab {ty}");
        let arc = t.s(&format!("{ty}.cab"));
        assert_eq!(cross(&t, &arc, None), fs.len());
        assert_eq!(Kpack::new().read_entry_to_memory(&arc, "한글/문서.txt", None).unwrap(), "안녕하세요".as_bytes());
    }
    // msi = Windows Installer 가 만든 빈 데이터베이스
    let ps = "$i = New-Object -ComObject WindowsInstaller.Installer; $d = $i.OpenDatabase($args[0], 3); $d.Commit()";
    std::fs::write(t.0.join("mk.ps1"), ps).unwrap();
    let o = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "mk.ps1", &t.s("x.msi")])
        .current_dir(&t.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "msi: {}", String::from_utf8_lossy(&o.stderr));
    assert!(cross(&t, &t.s("x.msi"), None) > 0);
}

#[test]
fn chm_을_7z_와_같게_읽는다() {
    let mut found = Vec::new();
    for root in [r"C:\Windows\Help", r"C:\Windows\hh.exe"] {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                for f in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                    if f.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("chm")) {
                        found.push(f.path());
                    }
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("chm")) {
                found.push(p);
            }
        }
    }
    found.sort_by_key(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0));
    let Some(chm) = found.first() else {
        eprintln!("chm 표본 없음, 건너뜀");
        return;
    };
    let t = Tmp::new("b_chm");
    let arc = t.s("x.chm");
    std::fs::copy(chm, &arc).unwrap();
    assert!(cross(&t, &arc, None) > 0);
}

// ─────────────────────────── 직접 만드는 형식 ───────────────────────────

/// cpio newc, 이름 바이트 그대로
fn cpio(items: &[(Vec<u8>, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut o = Vec::new();
    let one = |o: &mut Vec<u8>, ino: u32, name: &[u8], mode: u32, data: &[u8]| {
        let f = [ino, mode, 0, 0, 1, 1_700_000_000, data.len() as u32, 0, 0, 0, 0, name.len() as u32 + 1, 0];
        o.extend_from_slice(b"070701");
        for v in f {
            o.extend_from_slice(format!("{v:08X}").as_bytes());
        }
        o.extend_from_slice(name);
        o.push(0);
        while o.len() % 4 != 0 {
            o.push(0);
        }
        o.extend_from_slice(data);
        while o.len() % 4 != 0 {
            o.push(0);
        }
    };
    for (i, (name, data)) in items.iter().enumerate() {
        match data {
            Some(d) => one(&mut o, i as u32 + 1, name, 0o100644, d),
            None => one(&mut o, i as u32 + 1, name, 0o40755, &[]),
        }
    }
    one(&mut o, 0, b"TRAILER!!!", 0, &[]);
    o
}

/// ar (deb 꼴), GNU 짧은 이름
fn ar(items: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut o = b"!<arch>\n".to_vec();
    for (name, d) in items {
        o.extend_from_slice(format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 1_700_000_000, 0, 0, 100644, d.len()).as_bytes());
        o.extend_from_slice(d);
        if d.len() % 2 == 1 {
            o.push(b'\n');
        }
    }
    o
}

fn crc16(d: &[u8]) -> u16 {
    let mut c = 0u16;
    for &b in d {
        c ^= u16::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
        }
    }
    c
}

/// lzh 머리 단계 0, -lh0-(저장)
fn lzh(items: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut o = Vec::new();
    for (name, d) in items {
        let mut h = b"-lh0-".to_vec();
        h.extend_from_slice(&(d.len() as u32).to_le_bytes());
        h.extend_from_slice(&(d.len() as u32).to_le_bytes());
        h.extend_from_slice(&0x5865_6000u32.to_le_bytes());
        h.push(0x20);
        h.push(0);
        h.push(name.len() as u8);
        h.extend_from_slice(name);
        h.extend_from_slice(&crc16(d).to_le_bytes());
        o.push(h.len() as u8);
        o.push(h.iter().fold(0u8, |s, &b| s.wrapping_add(b)));
        o.extend_from_slice(&h);
        o.extend_from_slice(d);
    }
    o.push(0);
    o
}

/// arj 저장 방식
fn arj(items: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    fn block(h: &[u8]) -> Vec<u8> {
        let mut o = vec![0x60, 0xEA];
        o.extend_from_slice(&(h.len() as u16).to_le_bytes());
        o.extend_from_slice(h);
        o.extend_from_slice(&crc32fast::hash(h).to_le_bytes());
        o.extend_from_slice(&[0, 0]);
        o
    }
    let mut h = vec![30u8, 11, 1, 0, 0, 0, 2, 0];
    h.extend_from_slice(&0x5865_6000u32.to_le_bytes());
    h.extend_from_slice(&0x5865_6000u32.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&[0; 10]);
    h.extend_from_slice(b"x.arj\0\0");
    let mut o = block(&h);
    for (name, d) in items {
        let mut h = vec![30u8, 11, 1, 0, 0, 0, 0, 0];
        h.extend_from_slice(&0x5865_6000u32.to_le_bytes());
        h.extend_from_slice(&(d.len() as u32).to_le_bytes());
        h.extend_from_slice(&(d.len() as u32).to_le_bytes());
        h.extend_from_slice(&crc32fast::hash(d).to_le_bytes());
        h.extend_from_slice(&[0, 0, 0x20, 0, 0, 0]);
        h.resize(30, 0);
        h.extend_from_slice(name);
        h.extend_from_slice(b"\0\0");
        o.extend_from_slice(&block(&h));
        o.extend_from_slice(d);
    }
    o.extend_from_slice(&[0x60, 0xEA, 0, 0]);
    o
}

#[test]
fn cpio_deb_lzh_arj_를_7z_와_같게_읽는다() {
    let t = Tmp::new("b_mine");
    let big = text(150_000, 11);
    let c = cpio(&[
        (b"dir".to_vec(), None),
        (b"dir/a.txt".to_vec(), Some(b"cpio-data".to_vec())),
        ("dir/유니.txt".as_bytes().to_vec(), Some(big.clone())),
    ]);
    std::fs::write(t.0.join("x.cpio"), c).unwrap();
    // 7-Zip 은 UTF-8 아닌 cpio 이름을 깨뜨림 = 우리만 확인
    let c = cpio(&[(b"a.txt".to_vec(), Some(b"cpio-data".to_vec())), ("유니.txt".as_bytes().to_vec(), Some(b"u".to_vec())), (cp949("옛이름.txt"), Some(b"legacy".to_vec()))]);
    std::fs::write(t.0.join("y.cpio"), c).unwrap();
    std::fs::write(t.0.join("x.deb"), ar(&[("debian-binary/", b"2.0\n".to_vec()), ("control.tar/", text(3001, 2)), ("data.tar/", big.clone())])).unwrap();
    let legacy = |n: &str, d: &[u8]| (cp949(n), d.to_vec());
    let items = [legacy("a.txt", b"lzh-data"), legacy("sub\\옛이름.txt", &big), legacy("한글.bin", b"x")];
    std::fs::write(t.0.join("x.lzh"), lzh(&items)).unwrap();
    std::fs::write(t.0.join("x.arj"), arj(&items)).unwrap();
    // 맥 7zz = lzh, arj 옛 이름을 깨뜨림 → 그 대조는 Windows 만
    let all: &[&str] = if cfg!(windows) { &["x.cpio", "x.deb", "x.lzh", "x.arj"] } else { &["x.cpio", "x.deb"] };
    for f in all {
        cross(&t, &t.s(f), None);
    }
    // 옛 이름 = CP949 판별, 상태 표시줄 인코딩
    let names: Vec<String> = Kpack::new().list(&t.s("y.cpio"), None).unwrap().into_iter().map(|e| e.path).collect();
    assert_eq!(names, ["a.txt", "유니.txt", "옛이름.txt"]);
    assert_eq!(name_encoding(&t.s("y.cpio")), Some(crate::names::NameEnc::Cp949));
    assert_eq!(Kpack::new().read_entry_to_memory(&t.s("y.cpio"), "옛이름.txt", None).unwrap(), b"legacy");
    let names: Vec<String> = Kpack::new().list(&t.s("x.lzh"), None).unwrap().into_iter().map(|e| e.path).collect();
    assert!(names.contains(&"sub/옛이름.txt".to_string()), "{names:?}");
    assert_eq!(name_encoding(&t.s("x.arj")), Some(crate::names::NameEnc::Cp949));
}

#[test]
fn 라우터가_14b_형식을_kpack_에_준다() {
    let r = crate::backend::Router::new();
    for ext in ["rar", "r00", "cbr", "cab", "wim", "msi", "chm", "cpio", "rpm", "deb", "xar", "pkg", "lzh", "lha", "arj", "nsis"] {
        assert_eq!(r.for_archive(&format!("x.{ext}")).id(), "kpack", "{ext}");
    }
}
