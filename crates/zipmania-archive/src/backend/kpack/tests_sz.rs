//! 7z, tar, 단일 스트림 시험 — 7z.exe 가 만든 것을 7z.exe 와 같게 읽고, 우리가 만든 것을 7z.exe 가 푸는지 (D3.32)

use super::arch::{open, Opened};
use super::*;
pub(super) use crate::backend::seven_cli::sz;
use crate::formats::{CompressFormat, OverwriteMode};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;


pub(super) struct Tmp(pub(super) PathBuf);

impl Tmp {
    pub(super) fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("zm_kpsz_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    pub(super) fn s(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 압축이 되는 글
pub(super) fn text(n: usize, seed: u64) -> Vec<u8> {
    let words = ["압축 ", "zip ", "mania ", "블록 ", "lzma2 ", "\n"];
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(words[(x % 6) as usize].as_bytes());
    }
    out.truncate(n);
    out
}

/// src 폴더 = 한글 이름, 빈 파일, 하위 폴더, 큰 파일
fn make_src(t: &Tmp) -> BTreeMap<String, Vec<u8>> {
    let mut m = BTreeMap::new();
    m.insert("src/한글문서.txt".to_string(), "안녕하세요 ZipMania".as_bytes().to_vec());
    m.insert("src/빈파일.dat".to_string(), Vec::new());
    m.insert("src/사진/가을.jpg".to_string(), b"jpeg-bytes".to_vec());
    m.insert("src/사진/2026/겨울.png".to_string(), text(70_000, 3));
    m.insert("src/big.bin".to_string(), text(3 << 20, 5));
    for (k, v) in &m {
        let p = t.0.join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v).unwrap();
    }
    m
}

/// 7z.exe 실행, 성공 필수
pub(super) fn z(t: &Tmp, args: &[&str]) {
    let o = Command::new(crate::backend::seven_cli::exe()).current_dir(&t.0).args(args).output().expect("7z.exe");
    assert!(o.status.success(), "7z {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// 7z.exe 결과 코드
fn z_ok(t: &Tmp, args: &[&str]) -> bool {
    Command::new(crate::backend::seven_cli::exe()).current_dir(&t.0).args(args).output().unwrap().status.success()
}

pub(super) fn opts(archive: &str, dest: &str, pw: Option<&str>) -> ExtractOptions {
    ExtractOptions {
        archive: archive.to_string(),
        dest: dest.to_string(),
        keep_paths: true,
        overwrite: OverwriteMode::Overwrite,
        password: pw.map(str::to_string),
        selected: Vec::new(),
        decisions: HashMap::new(),
    }
}

pub(super) fn no_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

pub(super) fn status(r: &ExtractResult) -> &'static str {
    match r {
        ExtractResult::Done { status, .. } => status,
        ExtractResult::Failed(e) => panic!("해제 실패: {} {}", e.code, e.message),
    }
}

fn cstatus(r: &CreateResult) -> &'static str {
    match r {
        CreateResult::Done { status, .. } => status,
        CreateResult::Failed(e) => panic!("만들기 실패: {} {}", e.code, e.message),
    }
}

/// 목록 (경로, 크기, 폴더), 구분자 /
pub(super) fn shape(v: &[ArchiveEntry]) -> Vec<(String, u64, bool)> {
    let mut s: Vec<_> = v.iter().map(|e| (e.path.replace('\\', "/"), e.size, e.is_dir)).collect();
    s.sort();
    s
}

/// dest 아래 파일들 = want
fn same_files(dest: &Path, want: &BTreeMap<String, Vec<u8>>) {
    for (k, v) in want {
        let got = std::fs::read(dest.join(k)).unwrap_or_else(|e| panic!("{k}: {e}"));
        assert!(got == *v, "{k}: 내용 다름");
    }
}

#[test]
fn 칠집이_만든_7z_와_tar_를_7z_와_같게_읽는다() {
    let t = Tmp::new("cross");
    let want = make_src(&t);
    let cases: &[(&str, &[&str])] = &[
        ("lzma2.7z", &["-t7z", "-mx5"]),
        ("solid9.7z", &["-t7z", "-mx9", "-ms=on"]),
        ("lzma.7z", &["-t7z", "-m0=LZMA"]),
        ("ppmd.7z", &["-t7z", "-m0=PPMd"]),
        ("bz.7z", &["-t7z", "-m0=BZip2"]),
        ("defl.7z", &["-t7z", "-m0=Deflate"]),
        ("copy.7z", &["-t7z", "-m0=Copy"]),
        ("bcj2.7z", &["-t7z", "-mf=BCJ2"]),
        ("plain.tar", &["-ttar"]),
    ];
    for (name, sw) in cases {
        let mut args = vec!["a", "-y"];
        args.extend_from_slice(sw);
        args.extend_from_slice(&[name, "src"]);
        z(&t, &args);
        let arc = t.s(name);
        assert!(matches!(open(&arc, None), Ok(Opened::Mine(_))), "{name}");
        let ours = Kpack::new().list(&arc, None).unwrap();
        let theirs = sz().list(&arc, None).unwrap();
        assert_eq!(shape(&ours), shape(&theirs), "{name}");
        for (o, th) in ours.iter().zip(&theirs) {
            assert_eq!(o.modified, th.modified, "{name} {}", o.path);
        }
        let dest = t.s(&format!("out_{name}"));
        assert_eq!(status(&Kpack::new().extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel())), "ok", "{name}");
        same_files(Path::new(&dest), &want);
        let rep = Kpack::new().test_report(&arc, None, &mut |_| {}, no_cancel()).unwrap();
        assert!(rep.len() == ours.len() && rep.iter().all(|r| r.ok), "{name}");
        let m = Kpack::new().read_entry_to_memory(&arc, "src/사진/2026/겨울.png", None).unwrap();
        assert!(m == want["src/사진/2026/겨울.png"]);
    }
}

#[test]
fn 단일_스트림을_7z_와_같게_읽는다() {
    let t = Tmp::new("single");
    let data = text(400_000, 9);
    std::fs::write(t.0.join("원본.txt"), &data).unwrap();
    z(&t, &["a", "-y", "-ttar", "백업.tar", "원본.txt"]);
    let cases: &[(&str, &[&str], &str)] = &[
        ("원본.txt.gz", &["-tgzip"], "원본.txt"),
        ("원본.txt.bz2", &["-tbzip2"], "원본.txt"),
        ("원본.txt.xz", &["-txz"], "원본.txt"),
        ("백업.tgz", &["-tgzip"], "백업.tar"),
        ("백업.tbz2", &["-tbzip2"], "백업.tar"),
    ];
    for (name, sw, input) in cases {
        let mut args = vec!["a", "-y"];
        args.extend_from_slice(sw);
        args.extend_from_slice(&[name, input]);
        z(&t, &args);
        let arc = t.s(name);
        let ours = Kpack::new().list(&arc, None).unwrap();
        let theirs = sz().list(&arc, None).unwrap();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].path, theirs[0].path, "{name}");
        let dest = t.s(&format!("out_{name}"));
        assert_eq!(status(&Kpack::new().extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel())), "ok", "{name}");
        let got = std::fs::read(Path::new(&dest).join(&ours[0].path)).unwrap();
        assert!(got == std::fs::read(t.0.join(input)).unwrap(), "{name}: 내용 다름");
    }
}

#[test]
fn 암호_7z_는_암호를_묻고_틀리면_알린다() {
    let t = Tmp::new("pw");
    let want = make_src(&t);
    z(&t, &["a", "-y", "-t7z", "-p비밀", "data.7z", "src"]);
    z(&t, &["a", "-y", "-t7z", "-p비밀", "-mhe=on", "hdr.7z", "src"]);
    let k = Kpack::new();
    let data = t.s("data.7z");
    assert_eq!(k.list(&data, None).unwrap().len(), want.len() + 3);
    let dest = t.s("o1");
    let code = |r: ExtractResult| match r {
        ExtractResult::Failed(e) => e.code,
        ExtractResult::Done { status, .. } => status.to_string(),
    };
    assert_eq!(code(k.extract(&opts(&data, &dest, None), &mut |_| {}, no_cancel())), "password_required");
    assert_eq!(code(k.extract(&opts(&data, &dest, Some("틀림")), &mut |_| {}, no_cancel())), "wrong_password");
    assert_eq!(code(k.extract(&opts(&data, &dest, Some("비밀")), &mut |_| {}, no_cancel())), "ok");
    same_files(Path::new(&dest), &want);

    let hdr = t.s("hdr.7z");
    assert_eq!(k.list(&hdr, None).unwrap_err().code, "password_required");
    assert_eq!(k.list(&hdr, Some("틀림")).unwrap_err().code, "wrong_password");
    assert_eq!(k.list(&hdr, Some("비밀")).unwrap().len(), want.len() + 3);
    assert_eq!(k.read_entry_to_memory(&data, "src/한글문서.txt", Some("틀림")).unwrap_err().code, "wrong_password");
    assert_eq!(k.test_report(&data, None, &mut |_| {}, no_cancel()).unwrap_err().code, "password_required");
}

fn create(out: &str, inputs: &[String], fmt: CompressFormat, pw: Option<&str>, enc: bool, volume: Option<u64>) -> CreateResult {
    let o = CreateOptions {
        output: out.to_string(),
        inputs: inputs.to_vec(),
        format: fmt,
        level: 5,
        password: pw.map(str::to_string),
        encrypt_names: enc,
        zip_aes: false,
        volume,
        threads: None,
    };
    Kpack::new().create(&o, &mut |_| {}, no_cancel())
}

#[test]
fn 우리가_만든_7z_와_tar_를_7z_exe_가_푼다() {
    let t = Tmp::new("make");
    let want = make_src(&t);
    let inputs = vec![t.s("src")];
    let cases: [(&str, CompressFormat, Option<&str>, bool, Option<u64>); 4] = [
        ("a.7z", CompressFormat::SevenZip, None, false, None),
        ("p.7z", CompressFormat::SevenZip, Some("비밀"), true, None),
        ("v.7z", CompressFormat::SevenZip, None, false, Some(20_000)),
        ("a.tar", CompressFormat::Tar, None, false, None),
    ];
    for (name, fmt, pw, enc, vol) in cases {
        assert_eq!(cstatus(&create(&t.s(name), &inputs, fmt, pw, enc, vol)), "ok", "{name}");
        let first = if vol.is_some() { format!("{name}.001") } else { name.to_string() };
        assert!(t.0.join(&first).exists(), "{first}");
        let out = format!("x_{name}");
        let mut args = vec!["x".to_string(), "-y".to_string(), format!("-o{out}"), first.clone()];
        if let Some(p) = pw {
            args.push(format!("-p{p}"));
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        z(&t, &a);
        same_files(&t.0.join(&out), &want);
        if enc {
            assert!(!z_ok(&t, &["l", &first]), "헤더 암호인데 암호 없이 목록이 열림");
        }
        let ours = Kpack::new().list(&t.s(&first), pw).unwrap();
        assert_eq!(ours.len(), want.len() + 3, "{name}");
    }
}

#[test]
fn 편집은_지우고_더하고_교체한다() {
    let t = Tmp::new("edit");
    make_src(&t);
    std::fs::write(t.0.join("새파일.txt"), "새 항목").unwrap();
    std::fs::write(t.0.join("한글문서.txt"), "교체됨").unwrap();
    for name in ["e.7z", "e.tar"] {
        let fmt = if name.ends_with("7z") { CompressFormat::SevenZip } else { CompressFormat::Tar };
        assert_eq!(cstatus(&create(&t.s(name), &[t.s("src")], fmt, None, false, None)), "ok");
        let eo = EditOptions {
            archive: t.s(name),
            add: vec![t.s("새파일.txt")],
            remove: vec!["src/사진".to_string(), "src/big.bin".to_string()],
            password: None,
        };
        assert_eq!(cstatus(&Kpack::new().edit(&eo, &mut |_| {}, no_cancel())), "ok", "{name}");
        let mut names: Vec<String> = Kpack::new().list(&t.s(name), None).unwrap().into_iter().map(|e| e.path).collect();
        names.sort();
        assert_eq!(names, ["src", "src/빈파일.dat", "src/한글문서.txt", "새파일.txt"], "{name}");
        z(&t, &["t", name]);
        let theirs = shape(&sz().list(&t.s(name), None).unwrap());
        let ours = shape(&Kpack::new().list(&t.s(name), None).unwrap());
        assert_eq!(ours, theirs, "{name}");
    }
}

/// 이름이 보이는 암호 7z 에 더할 때 암호 없음/틀림 = 거부하고 원본 유지
#[test]
fn 암호_7z_에_더하려면_맞는_암호가_있어야_한다() {
    let t = Tmp::new("edit_pw");
    make_src(&t);
    std::fs::write(t.0.join("b.txt"), "새 항목").unwrap();
    let arc = t.s("p.7z");
    assert_eq!(cstatus(&create(&arc, &[t.s("src")], CompressFormat::SevenZip, Some("pw1234"), false, None)), "ok");
    let before = std::fs::read(&arc).unwrap();
    let edit = |pw: Option<&str>| {
        let e = EditOptions { archive: arc.clone(), add: vec![t.s("b.txt")], remove: vec![], password: pw.map(String::from) };
        match Kpack::new().edit(&e, &mut |_| {}, no_cancel()) {
            CreateResult::Failed(e) => e.code,
            r => cstatus(&r).to_string(),
        }
    };
    assert_eq!(edit(None), "password_required");
    assert_eq!(edit(Some("wrong")), "wrong_password");
    assert!(std::fs::read(&arc).unwrap() == before, "거부했는데 원본이 바뀌었다");
    assert_eq!(edit(Some("pw1234")), "ok");
    assert!(!z_ok(&t, &["t", "-pwrong", "p.7z", "b.txt"]), "더한 항목이 암호 없이 들어갔다");
    z(&t, &["t", "-ppw1234", "p.7z"]);
}

#[test]
fn 손상된_7z_는_항목_경고로_끝난다() {
    let t = Tmp::new("bad");
    make_src(&t);
    z(&t, &["a", "-y", "-t7z", "-ms=off", "-m0=LZMA", "bad.7z", "src"]);
    let arc = t.s("bad.7z");
    let mut b = std::fs::read(&arc).unwrap();
    let k = 32 + 300_000;
    b[k] ^= 0x55;
    std::fs::write(&arc, &b).unwrap();
    let dest = t.s("out");
    let r = Kpack::new().extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel());
    assert_eq!(status(&r), "warning");
    let rep = Kpack::new().test_report(&arc, None, &mut |_| {}, no_cancel()).unwrap();
    assert!(rep.iter().any(|r| !r.ok));
    assert_eq!(Kpack::new().test(&arc, None).unwrap_err().code, "corrupt");
}

#[test]
fn 만들기를_취소하면_기존_파일이_남는다() {
    let t = Tmp::new("cancel");
    make_src(&t);
    let out = t.s("c.7z");
    std::fs::write(&out, b"old").unwrap();
    let o = CreateOptions {
        output: out.clone(),
        inputs: vec![t.s("src")],
        format: CompressFormat::SevenZip,
        level: 5,
        password: None,
        encrypt_names: false,
        zip_aes: false,
        volume: None,
        threads: None,
    };
    let r = Kpack::new().create(&o, &mut |_| {}, Arc::new(AtomicBool::new(true)));
    assert_eq!(cstatus(&r), "canceled");
    assert_eq!(std::fs::read(&out).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 2, "임시 파일이 남았다");
}

#[test]
fn 라우터가_7z_tar_를_kpack_에_준다() {
    let r = crate::backend::Router::new();
    for a in ["a.7z", "a.cb7", "a.tar", "a.tgz", "a.gz", "a.bz2", "a.zst", "a.lzma", "a.xz", "a.7z.001"] {
        assert_eq!(r.for_archive(a).id(), "kpack", "{a}");
    }
    assert_eq!(r.for_format("7z").id(), "kpack");
    assert_eq!(r.for_format("tar").id(), "kpack");
    assert_eq!(r.for_format("zip").id(), "unzip");
}

/// 속도 대조(release, --ignored --nocapture), 같은 입력을 7z.exe 와 견줌
#[test]
#[ignore]
fn 속도_7z_대조() {
    let t = Tmp::new("bench");
    std::fs::create_dir_all(t.0.join("src")).unwrap();
    for i in 0..40 {
        std::fs::write(t.0.join(format!("src/f{i}.txt")), text(2 << 20, i + 1)).unwrap();
    }
    let mut small = Vec::new();
    for i in 0..2000 {
        small.push((format!("src/s/{i}.txt"), text(3000, i + 100)));
    }
    std::fs::create_dir_all(t.0.join("src/s")).unwrap();
    for (k, v) in &small {
        std::fs::write(t.0.join(k), v).unwrap();
    }
    let inputs = vec![t.s("src")];
    let time = |f: &mut dyn FnMut()| {
        let mut best = f64::MAX;
        for _ in 0..3 {
            let s = std::time::Instant::now();
            f();
            best = best.min(s.elapsed().as_secs_f64() * 1000.0);
        }
        best
    };
    for fmt in [CompressFormat::SevenZip, CompressFormat::Tar] {
        let ext = if fmt == CompressFormat::Tar { "tar" } else { "7z" };
        let o = |out: String| CreateOptions {
            output: out,
            inputs: inputs.clone(),
            format: fmt,
            level: 5,
            password: None,
            encrypt_names: false,
            zip_aes: false,
            volume: None,
            threads: None,
        };
        let ours = time(&mut || assert_eq!(cstatus(&Kpack::new().create(&o(t.s(&format!("k.{ext}"))), &mut |_| {}, no_cancel())), "ok"));
        let theirs = time(&mut || assert_eq!(cstatus(&sz().create(&o(t.s(&format!("z.{ext}"))), &mut |_| {}, no_cancel())), "ok"));
        let ks = std::fs::metadata(t.0.join(format!("k.{ext}"))).unwrap().len();
        let zs = std::fs::metadata(t.0.join(format!("z.{ext}"))).unwrap().len();
        eprintln!("create {ext}: kpack {ours:.0} ms ({ks} B), 7z.exe {theirs:.0} ms ({zs} B), {:.2}x", ours / theirs);
        let arc = t.s(&format!("z.{ext}"));
        let ours = time(&mut || {
            let d = t.s("ok");
            let _ = std::fs::remove_dir_all(&d);
            assert_eq!(status(&Kpack::new().extract(&opts(&arc, &d, None), &mut |_| {}, no_cancel())), "ok")
        });
        let theirs = time(&mut || {
            let d = t.s("oz");
            let _ = std::fs::remove_dir_all(&d);
            assert_eq!(status(&sz().extract(&opts(&arc, &d, None), &mut |_| {}, no_cancel())), "ok")
        });
        eprintln!("extract {ext}: kpack {ours:.0} ms, 7z.exe {theirs:.0} ms, {:.2}x", ours / theirs);
        let ours = time(&mut || assert!(Kpack::new().test_report(&arc, None, &mut |_| {}, no_cancel()).is_ok()));
        let theirs = time(&mut || assert!(sz().test_report(&arc, None, &mut |_| {}, no_cancel()).is_ok()));
        eprintln!("test {ext}: kpack {ours:.0} ms, 7z.exe {theirs:.0} ms, {:.2}x", ours / theirs);
    }
}
