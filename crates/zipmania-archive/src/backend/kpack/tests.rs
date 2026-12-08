//! KPack 백엔드 시험, 7z.exe 가 만든 파일을 7z.exe 와 같게 푸는지 대조 (D3.32)

use super::arch::{open, Opened};
use super::*;
use crate::backend::seven_cli::sz;
use crate::formats::OverwriteMode;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

fn kp() -> Kpack {
    Kpack::new()
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("zm_kpack_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn s(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 압축이 되는 글 + 난수 꼬리
fn corpus(n: usize, seed: u64) -> Vec<u8> {
    let words = ["압축 ", "zip ", "mania ", "xz ", "블록 ", "lzma2 ", "\n"];
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        if x.is_multiple_of(11) {
            out.push(x as u8);
        } else {
            out.extend_from_slice(words[(x % 7) as usize].as_bytes());
        }
    }
    out.truncate(n);
    out
}

/// 7z.exe 로 xz 만들기, out = 아카이브 이름
fn make_xz(t: &Tmp, data: &[u8], out: &str, args: &[&str]) -> String {
    std::fs::write(t.0.join("in.bin"), data).unwrap();
    let o = Command::new(crate::backend::seven_cli::exe())
        .current_dir(&t.0)
        .args(["a", "-txz", "-y"])
        .args(args)
        .arg(out)
        .arg("in.bin")
        .output()
        .expect("7z.exe 실행 실패");
    assert!(o.status.success(), "xz 생성 실패 {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    std::fs::remove_file(t.0.join("in.bin")).unwrap();
    t.s(out)
}

fn opts(archive: &str, dest: &str) -> ExtractOptions {
    ExtractOptions {
        archive: archive.to_string(),
        dest: dest.to_string(),
        keep_paths: true,
        overwrite: OverwriteMode::Overwrite,
        password: None,
        selected: Vec::new(),
        decisions: HashMap::new(),
    }
}

fn no_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn status(r: &ExtractResult) -> &'static str {
    match r {
        ExtractResult::Done { status, .. } => status,
        ExtractResult::Failed(e) => panic!("해제 실패: {} {}", e.code, e.message),
    }
}

#[test]
fn 칠집이_만든_xz_를_7z_와_같게_푼다() {
    let t = Tmp::new("same");
    let data = corpus(3 << 20, 7);
    let settings: [&[&str]; 5] = [
        &["-mmt1"],
        &["-mmt4", "-ms=256k"],
        &["-mcrc=0"],
        &["-mcrc=8"],
        &["-mcrc=32", "-ms=1m"],
    ];
    for (i, s) in settings.iter().enumerate() {
        for name in ["a.xz", "b.txz"] {
            let arc = make_xz(&t, &data, &format!("{i}{name}"), s);
            let ours = kp().list(&arc, None).unwrap();
            let theirs = sz().list(&arc, None).unwrap();
            assert_eq!(ours.len(), 1);
            assert_eq!((&ours[0].path, ours[0].size), (&theirs[0].path, theirs[0].size), "{s:?} {name}");
            let entry = ours[0].path.clone();

            let dest = t.s(&format!("out{i}{name}"));
            assert_eq!(status(&kp().extract(&opts(&arc, &dest), &mut |_| {}, no_cancel())), "ok");
            assert!(std::fs::read(Path::new(&dest).join(&entry)).unwrap() == data, "{s:?} {name}: 내용 다름");

            kp().test(&arc, None).unwrap();
            let rep = kp().test_report(&arc, None, &mut |_| {}, no_cancel()).unwrap();
            assert!(rep.len() == 1 && rep[0].ok, "{s:?}: {rep:?}");
            assert!(kp().read_entry_to_memory(&arc, &entry, None).unwrap() == data);

            let f = t.0.join(format!("one{i}{name}"));
            kp().extract_entry_to_file(&arc, &entry, &f, None).unwrap();
            assert!(std::fs::read(&f).unwrap() == data);
        }
    }
}

#[test]
fn 이름_규칙은_7z_백엔드와_같다() {
    let t = Tmp::new("names");
    let data = corpus(1000, 3);
    for name in ["x.tar.xz", "y.txz", "z.xz"] {
        let arc = make_xz(&t, &data, name, &[]);
        let ours = kp().list(&arc, None).unwrap();
        let theirs = sz().list(&arc, None).unwrap();
        assert_eq!(ours[0].path, theirs[0].path, "{name}");
    }
}

#[test]
fn bcj_필터_xz_도_우리가_푼다() {
    let t = Tmp::new("bcj");
    let data = corpus(200_000, 11);
    let arc = make_xz(&t, &data, "bcj.xz", &["-mf=BCJ"]);
    assert!(matches!(open(&arc, None), Ok(Opened::Mine(_))));
    let dest = t.s("out");
    assert_eq!(status(&Kpack::new().extract(&opts(&arc, &dest), &mut |_| {}, no_cancel())), "ok");
    assert!(std::fs::read(t.0.join("out/bcj")).unwrap() == data);
}

#[test]
fn 손상되면_경고하고_기존_파일을_지킨다() {
    let t = Tmp::new("bad");
    let data = corpus(500_000, 13);
    let arc = make_xz(&t, &data, "bad.xz", &["-ms=64k"]);
    let mut b = std::fs::read(&arc).unwrap();
    let k = b.len() / 2;
    b[k] ^= 0x10;
    std::fs::write(&arc, &b).unwrap();
    assert!(matches!(open(&arc, None), Ok(Opened::Mine(_))), "블록 안 손상은 우리 몫");

    let dest = t.0.join("out");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("bad"), b"original").unwrap();
    let r = kp().extract(&opts(&arc, &dest.to_string_lossy()), &mut |_| {}, no_cancel());
    assert_eq!(status(&r), "warning");
    assert_eq!(std::fs::read(dest.join("bad")).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1, "임시 파일이 남았다");

    let rep = kp().test_report(&arc, None, &mut |_| {}, no_cancel()).unwrap();
    assert!(!rep[0].ok);
    assert_eq!(kp().test(&arc, None).unwrap_err().code, "corrupt");
    assert!(kp().extract_entry_to_file(&arc, "bad", &dest.join("bad"), None).is_err());
    assert_eq!(std::fs::read(dest.join("bad")).unwrap(), b"original");
}

#[test]
fn 잘린_파일은_손상으로_알린다() {
    let t = Tmp::new("cut");
    let data = corpus(100_000, 17);
    let arc = make_xz(&t, &data, "cut.xz", &[]);
    let b = std::fs::read(&arc).unwrap();
    std::fs::write(&arc, &b[..b.len() - 20]).unwrap();
    assert!(matches!(open(&arc, None), Ok(Opened::Refused(_))));
    assert_eq!(kp().list(&arc, None).unwrap_err().code, "corrupt");
}

#[test]
fn 취소하면_파일을_남기지_않는다() {
    let t = Tmp::new("cancel");
    let arc = make_xz(&t, &corpus(2 << 20, 19), "c.xz", &[]);
    let dest = t.s("out");
    let r = kp().extract(&opts(&arc, &dest), &mut |_| {}, Arc::new(AtomicBool::new(true)));
    assert_eq!(status(&r), "canceled");
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
}

#[test]
fn 메모리_해제는_실제_출력에_상한을_건다() {
    let t = Tmp::new("cap");
    let arc = make_xz(&t, &vec![0u8; 1 << 20], "z.xz", &[]);
    let Ok(Opened::Mine(a)) = open(&arc, None) else { panic!("열지 못함") };
    let cancel = AtomicBool::new(false);
    let mode = Mode::Mem { limit: 1000, out: Vec::new(), over: false };
    let mut sink = Sink::new(a.entries(), None, mode, &cancel, None);
    assert!(a.extract(&arc, None, &mut sink).is_err());
    assert!(matches!(sink.mode, Mode::Mem { over: true, ref out, .. } if out.len() <= 1000));
    let mut seen = Vec::new();
    let rep = kp()
        .scan_report(&arc, None, 4096, Box::new(move |_, b| { seen.push(b.len()); "clean".into() }), &mut |_| {}, no_cancel())
        .unwrap();
    assert_eq!(rep[0].status, "skipped");
    let rep = kp()
        .scan_report(&arc, None, 2 << 20, Box::new(|_, b| if b.len() == 1 << 20 { "clean".into() } else { "error".into() }), &mut |_| {}, no_cancel())
        .unwrap();
    assert_eq!(rep[0].status, "clean");
}

#[test]
fn 빈_xz_도_푼다() {
    let t = Tmp::new("empty");
    let arc = make_xz(&t, b"", "e.xz", &[]);
    let dest = t.s("out");
    assert_eq!(status(&kp().extract(&opts(&arc, &dest), &mut |_| {}, no_cancel())), "ok");
    assert_eq!(std::fs::read(t.0.join("out/e")).unwrap().len(), 0);
}

#[cfg(test)]
mod test_report_tests {
    use super::super::finish_test_report;
    use crate::models::TestEntry;

    fn entry(ok: bool) -> TestEntry {
        TestEntry {
            path: "a.txt".into(),
            is_dir: false,
            expected_crc: Some(1),
            actual_crc: Some(if ok { 1 } else { 2 }),
            ok,
        }
    }

    /// 미완료 → 부분 결과를 성공으로 주지 않음
    #[test]
    fn 마치지_못한_검사는_성공이_아니다() {
        let e = finish_test_report(false, 1, vec![entry(true)]).expect_err("부분 결과를 성공으로 줬다");
        assert_eq!(e.code, "corrupt");
        // 결과 0개도 같다
        assert!(finish_test_report(false, 0, Vec::new()).is_err());
    }

    /// 운영 코드가 판정 함수를 거치는지 소스로 확인(D3.5)
    #[test]
    fn 상세_테스트는_판정_함수를_거친다() {
        let src = include_str!("mod.rs");
        assert!(
            src.contains("finish_test_report(completed, n, report)"),
            "test_report 가 판정 함수를 거치지 않는다(부분 결과가 성공으로 샌다)"
        );
    }

    /// 결과 없는 항목 있으면 성공 아님
    #[test]
    fn 결과가_빠진_항목이_있으면_성공이_아니다() {
        let e = finish_test_report(true, 3, vec![entry(true), entry(true)])
            .expect_err("두 개만 검사하고 성공으로 줬다");
        assert_eq!(e.code, "corrupt");
        assert!(e.message.contains("2/3"), "몇 개가 빠졌는지 알려 주지 않는다: {}", e.message);
        // 목록 수만큼 도착 시 통과
        assert!(finish_test_report(true, 2, vec![entry(true), entry(true)]).is_ok());
    }

    /// 개별 CRC 오류 = 오류 아닌 결과, 마쳤으면 그대로 반환
    #[test]
    fn 마친_검사는_항목_실패를_그대로_돌려준다() {
        let r = finish_test_report(true, 2, vec![entry(true), entry(false)]).expect("마친 검사다");
        assert_eq!(r.len(), 2);
        assert!(!r[1].ok, "깨진 항목 표시가 사라졌다");
    }
}
