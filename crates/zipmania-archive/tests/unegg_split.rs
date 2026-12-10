//! 분할 EGG 통합 테스트, 픽스처 test.egg, test2.egg 를 잘라 만든 합성 볼륨 세트
//! 볼륨 = EGG 헤더(id) + 분할 필드(prev, next) + END + 이어지는 데이터 (D3.9)

use std::path::{Path, PathBuf};

use zipmania_archive::backend::unegg::egg;
use zipmania_archive::backend::unegg::Unegg;
use zipmania_archive::ArchiveBackend;

const ENTRY_NAME: &str = "EGG_Specification.pdf";
const SIG_SPLIT: u32 = 0x24F5_A262;
const SIG_END: u32 = 0x08E2_8222;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn tempdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("zipmania_split_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// 볼륨 머리 = EGGA + version + id + reserved + 분할 필드 + END
fn volume_head(version: [u8; 2], id: u32, prev: u32, next: u32) -> Vec<u8> {
    let mut h = Vec::new();
    h.extend_from_slice(b"EGGA");
    h.extend_from_slice(&version);
    h.extend_from_slice(&id.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&SIG_SPLIT.to_le_bytes());
    h.push(0);
    h.extend_from_slice(&8u16.to_le_bytes());
    h.extend_from_slice(&prev.to_le_bytes());
    h.extend_from_slice(&next.to_le_bytes());
    h.extend_from_slice(&SIG_END.to_le_bytes());
    h
}

/// 원본 EGG → dir/<base>.vol1.egg .. volN.egg, 볼륨 id = 세트 이름에서 정한 값 + 번호
fn make_split(src: &Path, dir: &Path, base: &str, parts: usize) -> Vec<PathBuf> {
    make_split_ids(src, dir, base, parts, base.bytes().fold(0x1000u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) << 8)
}

fn make_split_ids(src: &Path, dir: &Path, base: &str, parts: usize, id_base: u32) -> Vec<PathBuf> {
    let data = std::fs::read(src).unwrap();
    let head = egg::read_head(&data).unwrap();
    assert!(!head.in_set());
    let version = [data[4], data[5]];
    let body = &data[head.len..];
    let chunk = body.len().div_ceil(parts);
    let id = |i: usize| id_base + 1 + i as u32;
    let mut out = Vec::new();
    for (i, piece) in body.chunks(chunk).enumerate() {
        let prev = if i == 0 { 0 } else { id(i - 1) };
        let next = if (i + 1) * chunk >= body.len() { 0 } else { id(i + 1) };
        let mut v = volume_head(version, id(i), prev, next);
        v.extend_from_slice(piece);
        let p = dir.join(format!("{base}.vol{}.egg", i + 1));
        std::fs::write(&p, v).unwrap();
        out.push(p);
    }
    assert_eq!(out.len(), parts);
    out
}

/// 픽스처 첫 파일 항목 이름
fn entry_of(path: &Path) -> String {
    let entries = Unegg::new().list(&s(path), None).unwrap();
    entries.iter().find(|e| !e.is_dir).unwrap().path.clone()
}

fn original(name: &str, password: Option<&str>) -> Vec<u8> {
    let f = fixture(name);
    Unegg::new().read_entry_to_memory(&s(&f), &entry_of(&f), password).unwrap()
}

#[test]
fn 분할_egg_목록과_해제가_원본과_같다() {
    let d = tempdir("basic");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 3);
    let be = Unegg::new();

    let entries = be.list(&s(&vols[0]), None).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, ENTRY_NAME);

    let bytes = be.read_entry_to_memory(&s(&vols[0]), ENTRY_NAME, None).unwrap();
    assert_eq!(bytes, original("test.egg", None));
    be.test(&s(&vols[0]), None).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 중간_볼륨으로_열어도_세트_전체를_읽는다() {
    let d = tempdir("middle");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 4);
    let be = Unegg::new();
    for v in &vols[1..] {
        let bytes = be.read_entry_to_memory(&s(v), ENTRY_NAME, None).unwrap();
        assert_eq!(bytes.len(), original("test.egg", None).len(), "{}", v.display());
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 빠진_볼륨은_missing_volume_과_그_이름() {
    let d = tempdir("missing");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 3);
    std::fs::remove_file(&vols[2]).unwrap();
    let e = Unegg::new().list(&s(&vols[0]), None).expect_err("빠진 볼륨인데 열렸다");
    assert_eq!(e.code, "missing_volume", "{e:?}");
    assert!(e.message.ends_with("spec.vol3.egg"), "{e:?}");

    // 앞쪽이 빠짐 = 2번으로 열기, 1번 없음
    let vols = make_split(&fixture("test.egg"), &d, "two", 3);
    std::fs::remove_file(&vols[0]).unwrap();
    let e = Unegg::new().list(&s(&vols[1]), None).expect_err("1번이 없는데 열렸다");
    assert_eq!(e.code, "missing_volume", "{e:?}");
    assert!(e.message.ends_with("two.vol1.egg"), "{e:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 이름이_바뀐_볼륨도_id_로_찾는다() {
    let d = tempdir("renamed");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 3);
    std::fs::rename(&vols[1], d.join("다운로드 (1).egg")).unwrap();
    let bytes = Unegg::new().read_entry_to_memory(&s(&vols[0]), ENTRY_NAME, None).unwrap();
    assert_eq!(bytes, original("test.egg", None));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 같은_폴더의_다른_세트와_섞이지_않는다() {
    let d = tempdir("two_sets");
    let a = make_split_ids(&fixture("test.egg"), &d, "a", 3, 0x1000);
    let b = make_split_ids(&fixture("test2.egg"), &d, "b", 3, 0x1000);
    // id 가 같은 두 세트 = 이름이 같은 쪽 선택
    assert_eq!(
        Unegg::new().read_entry_to_memory(&s(&a[0]), ENTRY_NAME, None).unwrap(),
        original("test.egg", None)
    );
    assert_eq!(
        Unegg::new().read_entry_to_memory(&s(&b[0]), &entry_of(&fixture("test2.egg")), Some("test")).unwrap(),
        original("test2.egg", Some("test"))
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 암호_분할_egg() {
    let d = tempdir("password");
    let vols = make_split(&fixture("test2.egg"), &d, "secret", 3);
    let name = entry_of(&fixture("test2.egg"));
    let be = Unegg::new();
    let e = be.read_entry_to_memory(&s(&vols[0]), &name, None).expect_err("암호 없이 열렸다");
    assert_eq!(e.code, "password_required", "{e:?}");
    let e = be.read_entry_to_memory(&s(&vols[0]), &name, Some("nope")).expect_err("틀린 암호로 열렸다");
    assert_eq!(e.code, "wrong_password", "{e:?}");
    let bytes = be.read_entry_to_memory(&s(&vols[2]), &name, Some("test")).unwrap();
    assert_eq!(bytes, original("test2.egg", Some("test")));
    be.test(&s(&vols[0]), Some("test")).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 끊긴_사슬은_corrupt() {
    let d = tempdir("broken");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 3);
    // 2번의 prev 를 엉뚱한 값으로
    let mut v2 = std::fs::read(&vols[1]).unwrap();
    v2[21..25].copy_from_slice(&0xDEADu32.to_le_bytes());
    std::fs::write(&vols[1], v2).unwrap();
    let e = Unegg::new().list(&s(&vols[0]), None).expect_err("끊긴 사슬인데 열렸다");
    assert_eq!(e.code, "corrupt", "{e:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 여러_볼륨_선택은_세트_하나로() {
    let d = tempdir("dedupe");
    let vols = make_split(&fixture("test.egg"), &d, "spec", 3);
    let other = d.join("other.egg");
    std::fs::copy(fixture("test.egg"), &other).unwrap();
    let picked = vec![s(&vols[1]), s(&vols[0]), s(&other), s(&vols[2])];
    let out = zipmania_archive::volumes::dedupe_sets(&picked);
    assert_eq!(out, vec![s(&vols[0]), s(&other)]);

    // 구분자 표기가 달라도 같은 세트, 1번은 입력 표기 그대로
    let slash = s(&vols[0]).replace('\\', "/");
    let picked = vec![slash.clone(), s(&vols[1]), s(&vols[2])];
    assert_eq!(zipmania_archive::volumes::dedupe_sets(&picked), vec![slash]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn 세트_이름() {
    use zipmania_archive::volumes::egg_set_base;
    assert_eq!(egg_set_base("사진.vol1.egg"), Some("사진"));
    assert_eq!(egg_set_base("a.b.VOL12.EGG"), Some("a.b"));
    assert_eq!(egg_set_base("a.vol.egg"), None);
    assert_eq!(egg_set_base("a.volx.egg"), None);
    assert_eq!(egg_set_base(".vol1.egg"), None);
    assert_eq!(egg_set_base("a.vol1.zip"), None);
    assert_eq!(egg_set_base("a.볼륨1.egg"), None);
    assert_eq!(egg_set_base("a.é.egg"), None);
}

/// 실물 분할 세트(tests/fixtures/split, 알집 산출물, alkegi/unegg 시험 자료 CC0) → 볼륨 1번 경로
fn real_set(base: &str) -> String {
    s(&fixture(&format!("split/{base}.vol1.egg")))
}

fn crc_hex(data: &[u8]) -> String {
    let mut c = flate2::Crc::new();
    c.update(data);
    format!("{:08X}", c.sum())
}

/// 전체 해제 → 목록의 크기, CRC 와 파일 대조, 원본 기준값 (이름, 크기, CRC) 확인
fn extract_real(base: &str, expect: &[(&str, u64, &str)]) {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use zipmania_archive::{ExtractOptions, ExtractResult, OverwriteMode, Progress};

    let be = Unegg::new();
    let arc = real_set(base);
    let entries = be.list(&arc, None).unwrap();
    be.test(&arc, None).unwrap();

    let dest = tempdir(&format!("real_{base}"));
    let opts = ExtractOptions {
        archive: arc.clone(),
        dest: s(&dest),
        keep_paths: true,
        overwrite: OverwriteMode::Overwrite,
        password: None,
        selected: Vec::new(),
        decisions: Default::default(),
    };
    let mut prog = |_p: Progress| {};
    match be.extract(&opts, &mut prog, Arc::new(AtomicBool::new(false))) {
        ExtractResult::Done { status, .. } => assert_eq!(status, "ok", "{base}"),
        ExtractResult::Failed(e) => panic!("{base} 해제 실패: {} {}", e.code, e.message),
    }
    for e in entries.iter().filter(|e| !e.is_dir) {
        let data = std::fs::read(dest.join(&e.path)).unwrap();
        assert_eq!(data.len() as u64, e.size, "{base}/{}", e.path);
        if let Some(crc) = &e.crc {
            assert_eq!(&crc_hex(&data), crc, "{base}/{}", e.path);
        }
    }
    for (name, len, crc) in expect {
        let data = std::fs::read(dest.join(name)).unwrap_or_else(|_| panic!("{base}: {name} 없음"));
        assert_eq!(data.len() as u64, *len, "{base}/{name}");
        assert_eq!(crc_hex(&data), *crc, "{base}/{name}");
    }
    let _ = std::fs::remove_dir_all(&dest);
}

#[test]
fn 실물_분할_egg_압축본을_푼다() {
    extract_real("split", &[("large_10M.txt", 10_485_774, "DEE4D582")]);
}

#[test]
fn 실물_분할_egg_무압축본을_푼다() {
    extract_real(
        "split_store",
        &[
            ("part0.bin", 40_000, "CEE0AFEE"),
            ("part1.bin", 40_000, "00BD73AD"),
            ("part2.bin", 40_000, "18B848E0"),
            ("part3.bin", 40_000, "D0333732"),
        ],
    );
}

#[test]
fn 실물_분할_egg_중간_볼륨으로_연다() {
    let mid = s(&fixture("split/split.vol5.egg"));
    let bytes = Unegg::new().read_entry_to_memory(&mid, "large_10M.txt", None).unwrap();
    assert_eq!(bytes.len(), 10_485_774);
    assert_eq!(crc_hex(&bytes), "DEE4D582");
}

/// 열린 파일 하나로는 나머지 볼륨을 찾을 수 없으므로 거부 (D3.5)
#[test]
fn 열린_파일의_분할_egg_는_미지원이다() {
    let dir = tempdir("by_file");
    let vols = make_split(&fixture("test.egg"), &dir, "byfile", 3);
    for v in &vols {
        let e = Unegg::new().list_file(std::fs::File::open(v).unwrap(), None).unwrap_err();
        assert_eq!(e.code, "unsupported");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
