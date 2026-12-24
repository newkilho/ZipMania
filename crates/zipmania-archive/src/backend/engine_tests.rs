//! 엔진 계약 시험 — 라우터가 고른 실제 엔진(zip = Unzip, 나머지 = Kpack)으로 해제, 만들기, 충돌, 경로 안전, 폭탄 상한 (D3.37)
//! 픽스처 생성과 교차 확인 = 7z.exe(배포 미포함)

use super::*;
use crate::formats::{derived_entry_name, CompressFormat, OverwriteMode};
use std::path::PathBuf;

/// 라우터 위임 껍데기 — 읽기 = 아카이브 확장자, 만들기 = 출력 형식
pub(crate) struct Routed(Router);

impl Routed {
    pub(crate) fn new() -> Self {
        Routed(Router::new())
    }

    fn fmt(f: CompressFormat) -> &'static str {
        match f {
            CompressFormat::SevenZip => "7z",
            CompressFormat::Zip => "zip",
            CompressFormat::Tar => "tar",
        }
    }
}

impl ArchiveBackend for Routed {
    fn id(&self) -> &'static str {
        "routed"
    }
    fn read_exts(&self) -> &'static [&'static str] {
        &[]
    }
    fn write_exts(&self) -> &'static [&'static str] {
        &[]
    }
    fn list(&self, a: &str, p: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        self.0.for_archive(a).list(a, p)
    }
    fn extract(&self, o: &ExtractOptions, pr: &mut ProgressFn<'_>, c: Arc<AtomicBool>) -> ExtractResult {
        self.0.for_archive(&o.archive).extract(o, pr, c)
    }
    fn create(&self, o: &CreateOptions, pr: &mut ProgressFn<'_>, c: Arc<AtomicBool>) -> CreateResult {
        self.0.for_format(Self::fmt(o.format)).create(o, pr, c)
    }
    fn edit(&self, o: &EditOptions, pr: &mut ProgressFn<'_>, c: Arc<AtomicBool>) -> CreateResult {
        self.0.for_archive(&o.archive).edit(o, pr, c)
    }
    fn test(&self, a: &str, p: Option<&str>) -> Result<(), ZipManiaError> {
        self.0.for_archive(a).test(a, p)
    }
    fn test_report(&self, a: &str, p: Option<&str>, pr: &mut ProgressFn<'_>, c: Arc<AtomicBool>) -> Result<Vec<TestEntry>, ZipManiaError> {
        self.0.for_archive(a).test_report(a, p, pr, c)
    }
    fn read_entry_to_memory(&self, a: &str, i: &str, p: Option<&str>) -> Result<Vec<u8>, ZipManiaError> {
        self.0.for_archive(a).read_entry_to_memory(a, i, p)
    }
    fn extract_entry_to_file(&self, a: &str, i: &str, d: &Path, p: Option<&str>) -> Result<(), ZipManiaError> {
        self.0.for_archive(a).extract_entry_to_file(a, i, d, p)
    }
}

mod integration_tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use crate::backend::seven_cli::exe;

    fn backend() -> Routed {
        Routed::new()
    }

    struct TempDir {
        path: PathBuf,
    }
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!("zipmania_dll_{}_{}", std::process::id(), tag));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("임시 폴더 생성 실패");
            TempDir { path }
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// 7z.exe 로 픽스처 아카이브 생성
    fn mk_fixture(dir: &Path, extra: &[&str], out: &str, inputs: &[&str]) {
        let mut cmd = Command::new(exe());
        cmd.current_dir(dir);
        cmd.args(["a", "-sccUTF-8", "-y"]);
        cmd.args(extra);
        cmd.arg(out);
        cmd.args(inputs);
        let o = cmd.output().expect("7z.exe 픽스처 생성 실행 실패");
        assert!(o.status.success(), "픽스처 생성 실패: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// 7z.exe t 교차검증
    fn exe_test(archive: &Path, password: Option<&str>) -> bool {
        let mut cmd = Command::new(exe());
        cmd.args(["t", "-y"]);
        if let Some(p) = password {
            cmd.arg(format!("-p{p}"));
        }
        cmd.arg(archive.to_str().unwrap());
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    }

    /// 단일 항목 추출도 대상을 먼저 자르지 않는다(7z)
    #[test]
    fn 단일_항목_추출은_대상을_먼저_자르지_않는다_7z() {
        let td = TempDir::new("entry_file_7z");
        let body = b"0123456789abcdef0123456789abcdef";
        fs::write(td.path.join("a.txt"), body).unwrap();
        mk_fixture(&td.path, &["-t7z", "-mx0"], "a.7z", &["a.txt"]);
        let arc = td.path.join("a.7z");

        // ── 1. 정상 추출 ──
        let out = td.path.join("뽑은것.txt");
        backend()
            .extract_entry_to_file(&arc.to_string_lossy(), "a.txt", &out, None)
            .expect("정상 항목 추출이 실패했다");
        assert_eq!(fs::read(&out).unwrap(), body);

        // ── 2. 손상 아카이브 — 기존 파일 보존 확인 ──
        // 무압축(-mx0) → 원본 바이트 그대로, 1바이트 뒤집어 CRC 파괴
        let mut raw = fs::read(&arc).unwrap();
        let at = raw
            .windows(body.len())
            .position(|w| w == body)
            .expect("무압축 데이터를 찾지 못했다");
        raw[at] ^= 0xFF;
        fs::write(&arc, &raw).unwrap();

        let keep = "기존 내용".as_bytes();
        fs::write(&out, keep).unwrap();
        let r = backend().extract_entry_to_file(&arc.to_string_lossy(), "a.txt", &out, None);
        assert!(r.is_err(), "CRC 가 깨졌는데 성공했다");
        assert_eq!(fs::read(&out).unwrap(), keep, "실패했는데 기존 파일이 잘렸다");

        // ── 3. 임시 파일이 남지 않는다 ──
        let left: Vec<String> = fs::read_dir(&td.path)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".zmtmp-"))
            .collect();
        assert!(left.is_empty(), "임시 파일이 남았다: {left:?}");
    }

    fn make_inputs(dir: &Path) {
        fs::write(dir.join("한글문서.txt"), "안녕하세요 ZipMania").unwrap();
        fs::write(dir.join("빈파일.dat"), b"").unwrap();
        fs::create_dir_all(dir.join("사진").join("2026")).unwrap();
        fs::write(dir.join("사진").join("가을.jpg"), b"jpeg-bytes").unwrap();
        fs::write(dir.join("사진").join("2026").join("겨울.png"), b"png").unwrap();
    }

    fn extract_opts(archive: &Path, dest: &Path, keep: bool, ow: OverwriteMode) -> ExtractOptions {
        ExtractOptions {
            archive: archive.to_str().unwrap().to_string(),
            dest: dest.to_str().unwrap().to_string(),
            keep_paths: keep,
            overwrite: ow,
            password: None,
            selected: vec![],
            decisions: Default::default(),
        }
    }

    fn extract_all(archive: &Path, dest: &Path, keep: bool, ow: OverwriteMode) -> ExtractResult {
        let cancel = Arc::new(AtomicBool::new(false));
        backend().extract(&extract_opts(archive, dest, keep, ow), &mut |_p| {}, cancel)
    }

    // ── (a) DLL 읽기 경로를 7z.exe 산출물로 검증 ──

    #[test]
    fn 읽기_7z솔리드_한글_빈파일_보존() {
        let td = TempDir::new("read7z");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt", "빈파일.dat", "사진"]);
        let archive = td.path.join("test.7z");

        let entries = backend().list(archive.to_str().unwrap(), None).expect("목록 실패");
        assert_eq!(entries.len(), 6, "엔트리 수: {entries:?}");
        assert!(entries.iter().any(|e| e.path == "한글문서.txt" && !e.is_dir));
        assert!(entries.iter().any(|e| e.path == "빈파일.dat" && e.size == 0));
        assert!(entries.iter().any(|e| e.path == "사진" && e.is_dir));
        assert!(entries.iter().any(|e| e.path.replace('\\', "/") == "사진/2026/겨울.png"));
    }

    #[test]
    fn 읽기_zip_한글_폴더판정() {
        let td = TempDir::new("readzip");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-tzip"], "test.zip", &["한글문서.txt", "사진"]);
        let archive = td.path.join("test.zip");

        let entries = backend().list(archive.to_str().unwrap(), None).expect("zip 목록 실패");
        assert!(entries.iter().any(|e| e.path == "한글문서.txt" && !e.is_dir));
        assert!(entries.iter().any(|e| e.is_dir));
    }

    #[test]
    fn 읽기_헤더암호_암호흐름() {
        let td = TempDir::new("mhe");
        fs::write(td.path.join("비밀.txt"), "top secret").unwrap();
        mk_fixture(&td.path, &["-t7z", "-mhe=on", "-pzipmania비밀"], "enc.7z", &["비밀.txt"]);
        let archive = td.path.join("enc.7z");
        let a = archive.to_str().unwrap();

        // 암호 없이 → password_required
        let e = backend().list(a, None).expect_err("암호없이 열림");
        assert_eq!(e.code, "password_required", "err={e:?}");
        // 틀린 암호 → wrong_password
        let e = backend().list(a, Some("틀린암호")).expect_err("틀린암호로 열림");
        assert_eq!(e.code, "wrong_password", "err={e:?}");
        // 올바른 암호 → 목록 성공
        let entries = backend().list(a, Some("zipmania비밀")).expect("올바른 암호 목록 실패");
        assert!(entries.iter().any(|e| e.path == "비밀.txt"));
    }

    // ── 해제 ──

    #[test]
    fn 전체해제_내용_한글_경로_보존() {
        let td = TempDir::new("ex_all");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt", "빈파일.dat", "사진"]);
        let archive = td.path.join("test.7z");
        let out = td.path.join("out");

        match extract_all(&archive, &out, true, OverwriteMode::Overwrite) {
            ExtractResult::Done { status, .. } => assert_eq!(status, "ok"),
            ExtractResult::Failed(e) => panic!("해제 실패: {e:?}"),
        }
        assert_eq!(fs::read_to_string(out.join("한글문서.txt")).unwrap(), "안녕하세요 ZipMania");
        assert_eq!(fs::metadata(out.join("빈파일.dat")).unwrap().len(), 0);
        assert!(out.join("사진").join("가을.jpg").exists());
        assert_eq!(fs::read(out.join("사진").join("2026").join("겨울.png")).unwrap(), b"png");
    }

    #[test]
    fn 선택항목_폴더만_재귀_해제() {
        let td = TempDir::new("ex_sel");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt", "빈파일.dat", "사진"]);
        let archive = td.path.join("test.7z");
        let out = td.path.join("out");

        let mut opts = extract_opts(&archive, &out, true, OverwriteMode::Overwrite);
        opts.selected = vec!["사진".to_string()];
        let cancel = Arc::new(AtomicBool::new(false));
        let r = backend().extract(&opts, &mut |_p| {}, cancel);
        assert!(matches!(r, ExtractResult::Done { status: "ok", .. }));

        assert!(out.join("사진").join("가을.jpg").exists());
        assert!(out.join("사진").join("2026").join("겨울.png").exists());
        assert!(!out.join("한글문서.txt").exists());
        assert!(!out.join("빈파일.dat").exists());
    }

    #[test]
    fn 덮어쓰기_정책_skip보존_overwrite교체() {
        let td = TempDir::new("ex_pol");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt"]);
        let archive = td.path.join("test.7z");
        let out = td.path.join("out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("한글문서.txt"), "기존내용").unwrap();

        assert!(matches!(
            extract_all(&archive, &out, true, OverwriteMode::Skip),
            ExtractResult::Done { .. }
        ));
        assert_eq!(fs::read_to_string(out.join("한글문서.txt")).unwrap(), "기존내용", "skip인데 덮어써짐");

        assert!(matches!(
            extract_all(&archive, &out, true, OverwriteMode::Overwrite),
            ExtractResult::Done { .. }
        ));
        assert_eq!(fs::read_to_string(out.join("한글문서.txt")).unwrap(), "안녕하세요 ZipMania", "overwrite인데 안바뀜");
    }

    #[test]
    fn 암호zip_해제_틀린암호_무암호_분류() {
        let td = TempDir::new("ex_pw");
        fs::write(td.path.join("secret.txt"), "top secret").unwrap();
        mk_fixture(&td.path, &["-tzip", "-pzipmaniaKey1"], "enc.zip", &["secret.txt"]);
        let archive = td.path.join("enc.zip");

        // 틀린 암호
        let mut opts = extract_opts(&archive, &td.path.join("w"), true, OverwriteMode::Overwrite);
        opts.password = Some("틀린암호".to_string());
        match backend().extract(&opts, &mut |_p| {}, Arc::new(AtomicBool::new(false))) {
            ExtractResult::Failed(e) => assert_eq!(e.code, "wrong_password", "err={e:?}"),
            ExtractResult::Done { status, .. } => panic!("틀린암호인데 완료: {status}"),
        }
        // 무암호
        let opts_n = extract_opts(&archive, &td.path.join("n"), true, OverwriteMode::Overwrite);
        match backend().extract(&opts_n, &mut |_p| {}, Arc::new(AtomicBool::new(false))) {
            ExtractResult::Failed(e) => assert_eq!(e.code, "password_required", "err={e:?}"),
            ExtractResult::Done { status, .. } => panic!("무암호인데 완료: {status}"),
        }
        // 올바른 암호
        let mut opts_ok = extract_opts(&archive, &td.path.join("ok"), true, OverwriteMode::Overwrite);
        opts_ok.password = Some("zipmaniaKey1".to_string());
        assert!(matches!(
            backend().extract(&opts_ok, &mut |_p| {}, Arc::new(AtomicBool::new(false))),
            ExtractResult::Done { .. }
        ));
        assert_eq!(fs::read_to_string(td.path.join("ok").join("secret.txt")).unwrap(), "top secret");
    }

    #[test]
    fn 충돌검사_기존파일만_반환() {
        let td = TempDir::new("conf");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt", "빈파일.dat", "사진"]);
        let archive = td.path.join("test.7z");
        let out = td.path.join("out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("한글문서.txt"), "기존").unwrap();

        let conflicts = backend()
            .find_conflicts(archive.to_str().unwrap(), out.to_str().unwrap(), true, &[], None)
            .expect("충돌 검사 실패");
        assert_eq!(conflicts, vec!["한글문서.txt".to_string()], "conflicts={conflicts:?}");
    }

    #[test]
    fn 대용량_해제_중_취소() {
        let td = TempDir::new("cancel");
        let src = td.path.join("src");
        fs::create_dir_all(&src).unwrap();
        let blob = vec![0u8; 4 * 1024 * 1024];
        for i in 0..40 {
            fs::write(src.join(format!("big_{i}.bin")), &blob).unwrap();
        }
        mk_fixture(&td.path, &["-t7z", "-mx=0"], "big.7z", &["src"]);
        let archive = td.path.join("big.7z");
        let out = td.path.join("out");

        let cancel = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let cancel_run = Arc::clone(&cancel);
        let started_cb = Arc::clone(&started);
        let a = archive.to_str().unwrap().to_string();
        let o = out.to_str().unwrap().to_string();

        let handle = std::thread::spawn(move || {
            let opts = ExtractOptions {
                archive: a,
                dest: o,
                keep_paths: true,
                overwrite: OverwriteMode::Overwrite,
        decisions: Default::default(),
                password: None,
                selected: vec![],
            };
            backend().extract(&opts, &mut move |_p| {
                started_cb.store(true, Ordering::SeqCst);
            }, cancel_run)
        });

        let deadline = Instant::now() + Duration::from_secs(20);
        while !started.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.store(true, Ordering::SeqCst);

        match handle.join().expect("해제 스레드 조인 실패") {
            ExtractResult::Done { status, .. } => assert_eq!(status, "canceled"),
            ExtractResult::Failed(e) => panic!("취소가 오류로 처리됨: {e:?}"),
        }
    }

    // ── 생성(DLL create → DLL read 왕복 + 7z.exe 교차검증) ──

    fn create_opts(out: &Path, inputs: &[String], fmt: CompressFormat, level: u8, pw: Option<&str>, enc: bool) -> CreateOptions {
        CreateOptions {
            output: out.to_str().unwrap().to_string(),
            inputs: inputs.to_vec(),
            format: fmt,
            level,
            password: pw.map(|s| s.to_string()),
            encrypt_names: enc,
            zip_aes: false,
            volume: None,
            threads: None,
        }
    }
    fn create(out: &Path, inputs: &[String], fmt: CompressFormat, level: u8, pw: Option<&str>, enc: bool) -> CreateResult {
        let cancel = Arc::new(AtomicBool::new(false));
        backend().create(&create_opts(out, inputs, fmt, level, pw, enc), &mut |_p| {}, cancel)
    }

    #[test]
    fn 생성_절대경로입력_basename저장_한글보존_왕복() {
        let td = TempDir::new("cr_7z");
        make_inputs(&td.path);
        let inputs = vec![
            td.path.join("한글문서.txt").to_str().unwrap().to_string(),
            td.path.join("빈파일.dat").to_str().unwrap().to_string(),
            td.path.join("사진").to_str().unwrap().to_string(),
        ];
        let out = td.path.join("out.7z");
        match create(&out, &inputs, CompressFormat::SevenZip, 5, None, false) {
            CreateResult::Done { status, .. } => assert_eq!(status, "ok"),
            CreateResult::Failed(e) => panic!("압축 실패: {e:?}"),
        }
        assert!(out.exists());

        // DLL 로 다시 읽어 왕복 검증
        let entries = backend().list(out.to_str().unwrap(), None).expect("생성물 목록 실패");
        assert!(entries.iter().any(|e| e.path == "한글문서.txt" && !e.is_dir));
        assert!(entries.iter().any(|e| e.path == "빈파일.dat"));
        assert!(entries.iter().any(|e| e.path == "사진" && e.is_dir));
        assert!(entries.iter().any(|e| e.path.replace('\\', "/") == "사진/2026/겨울.png"));
        assert!(!entries.iter().any(|e| e.path.contains(':')));

        // 7z.exe 교차검증
        assert!(exe_test(&out, None), "7z.exe t 가 생성물을 거부");

        // 내용 왕복(메모리 읽기)
        let bytes = backend().read_entry_to_memory(out.to_str().unwrap(), "한글문서.txt", None).unwrap();
        assert_eq!(bytes, "안녕하세요 ZipMania".as_bytes());
    }

    /// 분할 생성, 7z, zip 양쪽, 산출 = .001.., 7z.exe 가 .001 로 풀고 DLL 이 목록을 읽는다
    /// 볼륨 크기가 산출물보다 크면 분할 없이 대상 이름 하나
    #[test]
    fn 분할_생성은_7z_exe_가_푼다() {
        let td = TempDir::new("cr_split");
        // 압축되지 않는 입력 300KiB(레벨 0 도 겸함)
        let mut noise = vec![0u8; 300 * 1024];
        let mut x: u32 = 0x9E37_79B9;
        for b in noise.iter_mut() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        fs::write(td.path.join("잡음.bin"), &noise).unwrap();
        let inputs = vec![td.path.join("잡음.bin").to_str().unwrap().to_string()];

        for (fmt, name) in [(CompressFormat::SevenZip, "out.7z"), (CompressFormat::Zip, "out.zip")] {
            let out = td.path.join(name);
            let mut opts = create_opts(&out, &inputs, fmt, 0, None, false);
            opts.volume = Some(64 * 1024);
            let cancel = Arc::new(AtomicBool::new(false));
            let r = if fmt == CompressFormat::Zip {
                crate::backend::unzip::Unzip::new().create(&opts, &mut |_p| {}, cancel)
            } else {
                backend().create(&opts, &mut |_p| {}, cancel)
            };
            match r {
                CreateResult::Done { status, .. } => assert_eq!(status, "ok", "{name}"),
                CreateResult::Failed(e) => panic!("{name} 분할 압축 실패: {e:?}"),
            }
            assert!(!out.exists(), "{name}: 분할인데 통짜 파일이 생겼다");
            let v1 = crate::volumes::volume_name(&out, 1);
            assert!(v1.exists(), "{name}: .001 이 없다");
            assert!(crate::volumes::volume_name(&out, 5).exists(), "{name}: 볼륨 수가 모자란다");
            assert!(!crate::volumes::volume_name(&out, 6).exists(), "{name}: 볼륨이 많다");
            let last = fs::metadata(crate::volumes::volume_name(&out, 4)).unwrap().len();
            assert_eq!(last, 64 * 1024, "{name}: 중간 볼륨 크기가 다르다");

            // 7z.exe 교차검증(.001 로 열기)
            assert!(exe_test(&v1, None), "{name}: 7z.exe t 가 분할본을 거부");
            // DLL 목록(Split 핸들러 → 안의 아카이브)
            let entries = backend().list(v1.to_str().unwrap(), None).expect("분할본 목록 실패");
            assert!(entries.iter().any(|e| e.path == "잡음.bin"), "{name}: {entries:?}");
            // 내용 왕복
            let dest = td.path.join(format!("dest_{name}"));
            fs::create_dir_all(&dest).unwrap();
            let r = backend().extract(
                &extract_opts(&v1, &dest, true, OverwriteMode::Overwrite),
                &mut |_p| {},
                Arc::new(AtomicBool::new(false)),
            );
            assert!(matches!(r, ExtractResult::Done { status: "ok", .. }), "{name}: 해제 실패");
            assert_eq!(fs::read(dest.join("잡음.bin")).unwrap(), noise, "{name}: 내용이 다르다");

            // 임시 파일 잔류 없음
            assert!(
                fs::read_dir(&td.path).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".zmtmp-")),
                "{name}: 임시 파일이 남았다"
            );
        }

        // 볼륨이 산출물보다 크면 분할 없음
        let out = td.path.join("one.7z");
        let mut opts = create_opts(&out, &inputs, CompressFormat::SevenZip, 0, None, false);
        opts.volume = Some(4 << 30);
        let r = backend().create(&opts, &mut |_p| {}, Arc::new(AtomicBool::new(false)));
        assert!(matches!(r, CreateResult::Done { status: "ok", .. }));
        assert!(out.exists());
        assert!(!crate::volumes::volume_name(&out, 1).exists());

        // 장애 주입, 볼륨을 만들 수 없는 자리(없는 폴더) → engine_error 가 아니라 writer 원문
        let bad = td.path.join("없는폴더").join("x.7z");
        let mut opts = create_opts(&bad, &inputs, CompressFormat::SevenZip, 0, None, false);
        opts.volume = Some(64 * 1024);
        match backend().create(&opts, &mut |_p| {}, Arc::new(AtomicBool::new(false))) {
            CreateResult::Failed(e) => {
                assert_eq!(e.code, "output_error", "{e:?}");
                assert!(e.message.contains("임시 파일"), "{e:?}");
            }
            CreateResult::Done { .. } => panic!("없는 폴더에 성공했다"),
        }

        // 반대 방향, 7z.exe 가 만든 분할본을 우리가 읽는다
        mk_fixture(&td.path, &["-v64k", "-mx0"], "exe.7z", &["잡음.bin"]);
        let v1 = crate::volumes::volume_name(&td.path.join("exe.7z"), 1);
        assert!(v1.exists());
        let entries = backend().list(v1.to_str().unwrap(), None).expect("7z.exe 분할본 목록 실패");
        assert!(entries.iter().any(|e| e.path == "잡음.bin"));
        let bytes = backend().read_entry_to_memory(v1.to_str().unwrap(), "잡음.bin", None).unwrap();
        assert_eq!(bytes, noise);
    }

    #[test]
    fn 생성_zip_왕복_교차검증() {
        let td = TempDir::new("cr_zip");
        make_inputs(&td.path);
        let inputs = vec![td.path.join("한글문서.txt").to_str().unwrap().to_string()];
        let out = td.path.join("out.zip");
        assert!(matches!(
            create(&out, &inputs, CompressFormat::Zip, 5, None, false),
            CreateResult::Done { .. }
        ));
        let entries = backend().list(out.to_str().unwrap(), None).unwrap();
        assert!(entries.iter().any(|e| e.path == "한글문서.txt"));
        assert!(exe_test(&out, None), "7z.exe t 가 zip 생성물을 거부");
    }

    #[test]
    fn 압축_레벨_저장보다_최고가_작다() {
        let td = TempDir::new("cr_lv");
        let data = "ZipMania 압축 테스트 ".repeat(20000);
        fs::write(td.path.join("big.txt"), &data).unwrap();
        let input = vec![td.path.join("big.txt").to_str().unwrap().to_string()];
        let store = td.path.join("store.7z");
        let ultra = td.path.join("ultra.7z");
        assert!(matches!(create(&store, &input, CompressFormat::SevenZip, 0, None, false), CreateResult::Done { .. }));
        assert!(matches!(create(&ultra, &input, CompressFormat::SevenZip, 9, None, false), CreateResult::Done { .. }));
        let s0 = fs::metadata(&store).unwrap().len();
        let s9 = fs::metadata(&ultra).unwrap().len();
        assert!(s9 < s0, "최고({s9})가 저장({s0})보다 작아야 함");
    }

    #[test]
    fn 압축_암호zip_생성_후_해제_흐름() {
        let td = TempDir::new("cr_pw");
        fs::write(td.path.join("비밀.txt"), "top secret 내용").unwrap();
        let input = vec![td.path.join("비밀.txt").to_str().unwrap().to_string()];
        let out = td.path.join("enc.zip");
        assert!(matches!(
            create(&out, &input, CompressFormat::Zip, 5, Some("zipmaniaKey1"), false),
            CreateResult::Done { .. }
        ));
        assert!(exe_test(&out, Some("zipmaniaKey1")), "7z.exe t -p 거부");

        // 틀린 암호 해제 → wrong_password
        let mut w = extract_opts(&out, &td.path.join("w"), true, OverwriteMode::Overwrite);
        w.password = Some("틀린암호".to_string());
        match backend().extract(&w, &mut |_p| {}, Arc::new(AtomicBool::new(false))) {
            ExtractResult::Failed(e) => assert_eq!(e.code, "wrong_password", "err={e:?}"),
            ExtractResult::Done { status, .. } => panic!("틀린암호인데 완료: {status}"),
        }
        // 올바른 암호 해제 → 내용 보존
        let mut ok = extract_opts(&out, &td.path.join("ok"), true, OverwriteMode::Overwrite);
        ok.password = Some("zipmaniaKey1".to_string());
        assert!(matches!(
            backend().extract(&ok, &mut |_p| {}, Arc::new(AtomicBool::new(false))),
            ExtractResult::Done { .. }
        ));
        assert_eq!(fs::read_to_string(td.path.join("ok").join("비밀.txt")).unwrap(), "top secret 내용");
    }

    #[test]
    fn 압축_7z_헤더암호_생성() {
        let td = TempDir::new("cr_mhe");
        fs::write(td.path.join("secret.txt"), "hidden").unwrap();
        let input = vec![td.path.join("secret.txt").to_str().unwrap().to_string()];
        let out = td.path.join("mhe.7z");
        assert!(matches!(
            create(&out, &input, CompressFormat::SevenZip, 5, Some("암호키"), true),
            CreateResult::Done { .. }
        ));
        // 헤더암호 → 무암호 목록은 password_required
        let e = backend().list(out.to_str().unwrap(), None).expect_err("무암호로 목록됨");
        assert_eq!(e.code, "password_required", "err={e:?}");
        // 올바른 암호 목록 성공
        let entries = backend().list(out.to_str().unwrap(), Some("암호키")).expect("올바른 암호 목록 실패");
        assert!(entries.iter().any(|e| e.path == "secret.txt"));
        // 7z.exe 교차검증
        assert!(exe_test(&out, Some("암호키")), "7z.exe t -p 가 헤더암호 생성물 거부");
    }

    #[test]
    fn 압축_기존출력_교체() {
        let td = TempDir::new("cr_repl");
        fs::write(td.path.join("a.txt"), "AAA").unwrap();
        fs::write(td.path.join("b.txt"), "BBB").unwrap();
        let out = td.path.join("arc.7z");
        assert!(matches!(
            create(&out, &vec![td.path.join("a.txt").to_str().unwrap().to_string()], CompressFormat::SevenZip, 5, None, false),
            CreateResult::Done { .. }
        ));
        assert!(matches!(
            create(&out, &vec![td.path.join("b.txt").to_str().unwrap().to_string()], CompressFormat::SevenZip, 5, None, false),
            CreateResult::Done { .. }
        ));
        let entries = backend().list(out.to_str().unwrap(), None).unwrap();
        assert!(entries.iter().any(|e| e.path == "b.txt"));
        assert!(!entries.iter().any(|e| e.path == "a.txt"), "교체인데 이전 a.txt 잔존");
    }

    #[test]
    fn 압축_입력없으면_오류() {
        let td = TempDir::new("cr_empty");
        let out = td.path.join("x.7z");
        match create(&out, &[], CompressFormat::SevenZip, 5, None, false) {
            CreateResult::Failed(e) => assert_eq!(e.code, "no_input"),
            CreateResult::Done { .. } => panic!("입력이 없는데 완료됨"),
        }
    }

    #[test]
    fn 압축_중_취소_산출물_삭제() {
        let td = TempDir::new("cr_cancel");
        let src = td.path.join("src");
        fs::create_dir_all(&src).unwrap();
        let mut blob = vec![0u8; 4 * 1024 * 1024];
        for (i, b) in blob.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        for i in 0..40 {
            fs::write(src.join(format!("big_{i}.bin")), &blob).unwrap();
        }
        let out = td.path.join("big.7z");
        let input = vec![src.to_str().unwrap().to_string()];

        let cancel = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let cancel_run = Arc::clone(&cancel);
        let started_cb = Arc::clone(&started);
        let out_s = out.to_str().unwrap().to_string();

        let handle = std::thread::spawn(move || {
            let opts = CreateOptions {
                output: out_s,
                inputs: input,
                format: CompressFormat::SevenZip,
                level: 9,
                password: None,
                encrypt_names: false,
                zip_aes: false,
                volume: None,
                threads: None,
            };
            backend().create(&opts, &mut move |_p| {
                started_cb.store(true, Ordering::SeqCst);
            }, cancel_run)
        });

        let deadline = Instant::now() + Duration::from_secs(20);
        while !started.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.store(true, Ordering::SeqCst);

        match handle.join().expect("압축 스레드 조인 실패") {
            CreateResult::Done { status, .. } => assert_eq!(status, "canceled"),
            CreateResult::Failed(e) => panic!("취소가 오류로 처리됨: {e:?}"),
        }
        assert!(!out.exists(), "취소 후 불완전 아카이브 잔존");
    }

    /// 압축 실패 → 기존 아카이브 보존
    #[test]
    fn 압축_실패해도_기존_파일이_남는다() {
        let td = TempDir::new("cr_keep");
        make_inputs(&td.path);
        let out = td.path.join("기존.7z");
        fs::write(&out, "소중한 기존 아카이브".as_bytes()).unwrap();

        let opts = CreateOptions {
            output: out.to_str().unwrap().to_string(),
            inputs: vec![td.path.join("한글문서.txt").to_str().unwrap().to_string()],
            format: CompressFormat::SevenZip,
            level: 5,
            password: None,
            encrypt_names: false,
            zip_aes: false,
            volume: None,
            threads: None,
        };
        // Kpack 이 만들지 않는 형식 → 실패
        let broken = crate::backend::kpack::Kpack::new();
        let opts = CreateOptions { format: CompressFormat::Zip, ..opts };
        let mut prog = |_p: Progress| {};
        match broken.create(&opts, &mut prog, Arc::new(AtomicBool::new(false))) {
            CreateResult::Failed(_) => {}
            CreateResult::Done { status, .. } => panic!("실패해야 하는데 {status}"),
        }
        assert_eq!(
            fs::read(&out).unwrap(),
            "소중한 기존 아카이브".as_bytes(),
            "압축 실패로 기존 파일이 손상되었다"
        );
        // 임시 파일도 남기지 않는다
        let leftovers: Vec<String> = fs::read_dir(&td.path)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".zmtmp-"))
            .collect();
        assert!(leftovers.is_empty(), "임시 파일 잔존: {leftovers:?}");
    }

    /// 압축 취소 → 기존 아카이브 보존
    #[test]
    fn 압축_취소해도_기존_파일이_남는다() {
        let td = TempDir::new("cr_keep_cancel");
        let src = td.path.join("src");
        fs::create_dir_all(&src).unwrap();
        let mut blob = vec![0u8; 4 * 1024 * 1024];
        for (i, b) in blob.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        for i in 0..40 {
            fs::write(src.join(format!("big_{i}.bin")), &blob).unwrap();
        }
        let out = td.path.join("기존.7z");
        fs::write(&out, "소중한 기존 아카이브".as_bytes()).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let cancel_run = Arc::clone(&cancel);
        let started_cb = Arc::clone(&started);
        let out_s = out.to_str().unwrap().to_string();
        let input = vec![src.to_str().unwrap().to_string()];

        let handle = std::thread::spawn(move || {
            let opts = CreateOptions {
                output: out_s,
                inputs: input,
                format: CompressFormat::SevenZip,
                level: 9,
                password: None,
                encrypt_names: false,
                zip_aes: false,
                volume: None,
                threads: None,
            };
            backend().create(
                &opts,
                &mut move |_p| {
                    started_cb.store(true, Ordering::SeqCst);
                },
                cancel_run,
            )
        });

        let deadline = Instant::now() + Duration::from_secs(20);
        while !started.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.store(true, Ordering::SeqCst);
        let _ = handle.join().expect("압축 스레드 조인 실패");

        assert_eq!(
            fs::read(&out).unwrap(),
            "소중한 기존 아카이브".as_bytes(),
            "취소로 기존 파일이 사라졌다"
        );
    }

    /// 해제 취소 → 기존 파일 보존(7z = settle_pending 경로)
    #[test]
    fn 해제_취소해도_기존_파일이_남는다() {
        let td = TempDir::new("ex_keep_cancel");
        let src = td.path.join("src");
        fs::create_dir_all(&src).unwrap();
        // 항목 1개 고정, 여러 개면 취소 시점이 실행마다 달라진다
        fs::write(src.join("big.bin"), vec![b'q'; 64 * 1024 * 1024]).unwrap();
        mk_fixture(&td.path, &["-mx=0"], "a.7z", &["src"]);

        let dest = td.path.join("out");
        let victim = dest.join("src").join("big.bin");
        fs::create_dir_all(victim.parent().unwrap()).unwrap();
        let keep = "취소했으니 그대로여야 한다".as_bytes();
        fs::write(&victim, keep).unwrap();

        // 첫 보고 말고 몇 번 뒤에 취소, 첫 SetCompleted 는 GetStream 보다 선행 가능
        let cancel = Arc::new(AtomicBool::new(false));
        let flip = Arc::clone(&cancel);
        let seen = std::cell::Cell::new(0u32);
        let mut prog = move |_p: Progress| {
            seen.set(seen.get() + 1);
            if seen.get() >= 3 {
                flip.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        };
        let r = backend().extract(
            &extract_opts(&td.path.join("a.7z"), &dest, true, OverwriteMode::Overwrite),
            &mut prog,
            cancel,
        );
        match r {
            ExtractResult::Done { status, .. } => assert_eq!(status, "canceled"),
            ExtractResult::Failed(e) => panic!("해제 실패: {}", e.message),
        }
        assert_eq!(
            fs::read(&victim).unwrap(),
            keep,
            "취소가 기존 파일을 날렸다"
        );

        // 임시 파일도 남기지 않는다(마지막 항목은 settle_pending 이 치운다)
        fn leftovers(dir: &Path, out: &mut Vec<String>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    leftovers(&p, out);
                } else {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.contains(".zmtmp-") {
                        out.push(n);
                    }
                }
            }
        }
        let mut left = Vec::new();
        leftovers(&dest, &mut left);
        assert!(left.is_empty(), "임시 파일이 남았다: {left:?}");
    }

    /// 압축은 옆에 있는 파일을 건드리지 않는다(.zmtmp-* 도 지우지 않는다)
    #[test]
    fn 압축은_옆_파일을_건드리지_않는다() {
        let td = TempDir::new("tmp_sweep");
        make_inputs(&td.path);
        let out = td.path.join("결과.7z");

        // 임시 파일과 이름 모양이 같은 것들, 전부 보존 필요
        let looks_stale = td.path.join("결과.7z.zmtmp-999999-0");
        let mine = td.path.join(format!("결과.7z.zmtmp-{}-99", std::process::id()));
        let other = td.path.join("다른것.7z.zmtmp-999999-0");
        let from_archive = td.path.join("notes.zmtmp-123-456");
        for p in [&looks_stale, &mine, &other, &from_archive] {
            fs::write(p, b"x").unwrap();
        }

        let opts = CreateOptions {
            output: out.to_str().unwrap().to_string(),
            inputs: vec![td.path.join("한글문서.txt").to_str().unwrap().to_string()],
            format: CompressFormat::SevenZip,
            level: 1,
            password: None,
            encrypt_names: false,
            zip_aes: false,
            volume: None,
            threads: None,
        };
        let mut prog = |_p: Progress| {};
        match backend().create(&opts, &mut prog, Arc::new(AtomicBool::new(false))) {
            CreateResult::Done { status, .. } => assert_eq!(status, "ok"),
            CreateResult::Failed(e) => panic!("압축 실패: {}", e.message),
        }

        for p in [&looks_stale, &mine, &other, &from_archive] {
            assert!(p.exists(), "옆에 있던 파일을 지웠다: {}", p.display());
        }
        assert!(out.is_file(), "산출물이 없다");
    }

    /// 압축 입력 재귀는 링크를 따라가지 않는다
    #[test]
    fn 입력_재귀가_링크를_따라가지_않는다() {
        let td = TempDir::new("junction");
        let src = td.path.join("src");
        let outside = td.path.join("outside");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(src.join("안.txt"), "in").unwrap();
        fs::write(outside.join("밖.txt"), "out").unwrap();

        // 밖을 가리키는 정션 + 자기 조상을 가리키는 정션(순환)
        let ok1 = mklink_junction(&src.join("링크"), &outside);
        let ok2 = mklink_junction(&src.join("순환"), &td.path);
        if !ok1 && !ok2 {
            eprintln!("정션을 만들 수 없는 환경 — 건너뜀");
            return;
        }

        let out = td.path.join("결과.7z");
        let opts = CreateOptions {
            output: out.to_str().unwrap().to_string(),
            inputs: vec![src.to_str().unwrap().to_string()],
            format: CompressFormat::SevenZip,
            level: 1,
            password: None,
            encrypt_names: false,
            zip_aes: false,
            volume: None,
            threads: None,
        };
        let mut prog = |_p: Progress| {};
        // 링크 추적 시 미종료 또는 외부 파일 유입
        let r = backend().create(&opts, &mut prog, Arc::new(AtomicBool::new(false)));
        match r {
            CreateResult::Done { status, missing, .. } => {
                assert_eq!(status, "warning", "건너뛴 링크를 알리지 않는다: {missing:?}");
                assert!(
                    missing.iter().any(|m| m.reason == MissingReason::Link),
                    "{missing:?}"
                );
            }
            CreateResult::Failed(e) => panic!("압축 실패: {}", e.message),
        }

        let entries = backend().list(out.to_str().unwrap(), None).expect("목록 실패");
        let names: Vec<String> = entries.iter().map(|e| e.path.replace('\\', "/")).collect();
        assert!(names.iter().any(|n| n.ends_with("안.txt")), "정상 파일이 빠졌다: {names:?}");
        assert!(
            !names.iter().any(|n| n.ends_with("밖.txt")),
            "링크를 따라가 바깥 파일이 들어갔다: {names:?}"
        );
    }

    /// 디렉터리 정션 생성(권한 불필요), 실패 = false
    fn mklink_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// 편집도 임시 파일을 제자리로 이동만(원본 선삭제 없음)
    #[test]
    fn 편집_실패해도_원본이_남는다() {
        let td = TempDir::new("ed_keep");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt"]);
        let archive = td.path.join("test.7z");
        let before = fs::read(&archive).unwrap();

        // 추가할 원본 부재 → 편집 실패
        let opts = EditOptions {
            archive: archive.to_str().unwrap().to_string(),
            add: vec![td.path.join("없는파일.txt").to_str().unwrap().to_string()],
            remove: Vec::new(),
            password: None,
        };
        let mut prog = |_p: Progress| {};
        let _ = backend().edit(&opts, &mut prog, Arc::new(AtomicBool::new(false)));

        assert_eq!(fs::read(&archive).unwrap(), before, "편집 실패로 원본이 바뀌었다");
    }

    // ── 무결성 테스트 / 메모리 읽기 ──

    #[test]
    fn 무결성_테스트_정상_및_손상() {
        let td = TempDir::new("test_ok");
        make_inputs(&td.path);
        mk_fixture(&td.path, &["-t7z"], "test.7z", &["한글문서.txt", "사진"]);
        let archive = td.path.join("test.7z");
        backend().test(archive.to_str().unwrap(), None).expect("정상 아카이브 테스트 실패");

        // 손상: 바이트 일부를 뒤엎는다
        let mut bytes = fs::read(&archive).unwrap();
        let n = bytes.len();
        for b in bytes.iter_mut().skip(n / 2).take(64) {
            *b ^= 0xFF;
        }
        let broken = td.path.join("broken.7z");
        fs::write(&broken, &bytes).unwrap();
        assert!(backend().test(broken.to_str().unwrap(), None).is_err(), "손상인데 통과");
    }

    #[test]
    fn 메모리읽기_내부항목_바이트일치() {
        let td = TempDir::new("read_mem");
        let payload = "메모리 읽기 테스트 내용 ZipMania".as_bytes().to_vec();
        fs::write(td.path.join("문서.txt"), &payload).unwrap();
        fs::write(td.path.join("사이드.bin"), b"other").unwrap();
        mk_fixture(&td.path, &["-t7z"], "mem.7z", &["문서.txt", "사이드.bin"]);
        let archive = td.path.join("mem.7z");

        let bytes = backend()
            .read_entry_to_memory(archive.to_str().unwrap(), "문서.txt", None)
            .expect("메모리 읽기 실패");
        assert_eq!(bytes, payload, "읽은 바이트가 원본과 다름");
    }
}

mod single_stream_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn extract_to(arc: &Path, dest: &Path) -> ExtractResult {
        let opts = ExtractOptions {
            archive: arc.to_str().unwrap().to_string(),
            dest: dest.to_str().unwrap().to_string(),
            keep_paths: true,
            overwrite: OverwriteMode::Overwrite,
            password: None,
            selected: Vec::new(),
            decisions: Default::default(),
        };
        let mut prog = |_p: Progress| {};
        Routed::new().extract(&opts, &mut prog, Arc::new(AtomicBool::new(false)))
    }

    fn case(tag: &str, sw: &str, arc_name: &str) {
        let dir = std::env::temp_dir().join(format!("zipmania_ss_{}_{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("원본.txt"), "단일 스트림 내용").unwrap();

        let o = Command::new(crate::backend::seven_cli::exe())
            .current_dir(&dir)
            .args(["a", "-y", sw, arc_name, "원본.txt"])
            .output()
            .expect("7z.exe 실행 실패");
        assert!(o.status.success(), "픽스처 생성 실패: {}", String::from_utf8_lossy(&o.stdout));

        let arc = dir.join(arc_name);
        let sz = Routed::new();
        let entries = sz.list(arc.to_str().unwrap(), None).expect("목록 실패");
        eprintln!("[{tag}] 목록 = {entries:?}");
        assert!(!entries.is_empty(), "[{tag}] 목록이 비었다");

        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        match extract_to(&arc, &dest) {
            ExtractResult::Done { status, missing, .. } => {
                eprintln!("[{tag}] 해제 = {status} / {missing:?}")
            }
            ExtractResult::Failed(e) => panic!("[{tag}] 해제 실패: {} {}", e.code, e.message),
        }
        let produced: Vec<String> = fs::read_dir(&dest)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        eprintln!("[{tag}] 산출물 = {produced:?}");
        assert!(!produced.is_empty(), "[{tag}] 해제 후 대상 폴더가 비었다");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gz_목록과_해제() {
        case("gz", "-tgzip", "원본.txt.gz");
    }

    #[test]
    fn bz2_목록과_해제() {
        case("bz2", "-tbzip2", "원본.txt.bz2");
    }

    #[test]
    fn xz_목록과_해제() {
        case("xz", "-txz", "원본.txt.xz");
    }

    #[test]
    fn tgz_는_tar_로_풀린다() {
        // tar 별칭 = 안쪽이 tar, .tar 복원해야 2차 해제 가능
        let dir = std::env::temp_dir().join(format!("zipmania_ss_{}_tgz", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("원본.txt"), "tgz 내용").unwrap();
        let o = Command::new(crate::backend::seven_cli::exe())
            .current_dir(&dir)
            .args(["a", "-y", "-ttar", "백업.tar", "원본.txt"])
            .output()
            .expect("tar 생성 실패");
        assert!(o.status.success());
        let o = Command::new(crate::backend::seven_cli::exe())
            .current_dir(&dir)
            .args(["a", "-y", "-tgzip", "백업.tgz", "백업.tar"])
            .output()
            .expect("tgz 생성 실패");
        assert!(o.status.success());
        let _ = fs::remove_file(dir.join("백업.tar"));

        let arc = dir.join("백업.tgz");
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        match extract_to(&arc, &dest) {
            ExtractResult::Done { .. } => {}
            ExtractResult::Failed(e) => panic!("tgz 해제 실패: {} {}", e.code, e.message),
        }
        let produced: Vec<String> = fs::read_dir(&dest)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        eprintln!("[tgz] 산출물 = {produced:?}");
        assert!(produced.iter().any(|f| f.ends_with(".tar")), "tar 로 풀리지 않았다: {produced:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn 유도_이름_규칙() {
        #[cfg(windows)]
        assert_eq!(derived_entry_name(r"D:\원본.txt.bz2"), "원본.txt");
        #[cfg(target_os = "macos")]
        assert_eq!(derived_entry_name("/Users/a/원본.txt.bz2"), "원본.txt");
        assert_eq!(derived_entry_name("a.xz"), "a");
        assert_eq!(derived_entry_name("백업.tgz"), "백업.tar");
        assert_eq!(derived_entry_name("백업.tbz2"), "백업.tar");
        // 확장자 부재 시 원본 아카이브 덮어쓰기 방지용 이름 변경
        assert_eq!(derived_entry_name("확장자없음"), "확장자없음.out");
    }
}

mod conflict_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    /// a.txt("새 내용") zip 생성 + 대상 폴더에 a.txt("옛 내용") 배치
    fn setup(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zipmania_cf_{}_{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "새 내용").unwrap();
        let o = Command::new(crate::backend::seven_cli::exe())
            .current_dir(&dir)
            .args(["a", "-y", "-tzip", "arc.zip", "a.txt"])
            .output()
            .expect("zip 생성 실패");
        assert!(o.status.success());

        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("a.txt"), "옛 내용").unwrap();
        (dir.clone(), dir.join("arc.zip"), dest)
    }

    fn run(arc: &Path, dest: &Path, mode: OverwriteMode, decisions: &[(&str, OverwriteMode)]) {
        let opts = ExtractOptions {
            archive: arc.to_str().unwrap().to_string(),
            dest: dest.to_str().unwrap().to_string(),
            keep_paths: true,
            overwrite: mode,
            password: None,
            selected: Vec::new(),
            decisions: decisions
                .iter()
                .map(|(k, v)| (k.to_string(), *v))
                .collect(),
        };
        let mut prog = |_p: Progress| {};
        match Routed::new().extract(&opts, &mut prog, Arc::new(AtomicBool::new(false))) {
            ExtractResult::Done { .. } => {}
            ExtractResult::Failed(e) => panic!("해제 실패: {} {}", e.code, e.message),
        }
    }

    #[test]
    fn 덮어쓰기는_기존_파일을_바꾼다() {
        let (dir, arc, dest) = setup("ow");
        run(&arc, &dest, OverwriteMode::Overwrite, &[]);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "새 내용");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn 건너뛰기는_기존_파일을_보존한다() {
        let (dir, arc, dest) = setup("skip");
        run(&arc, &dest, OverwriteMode::Skip, &[]);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "옛 내용");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn 이름변경은_기존을_두고_새_이름으로_저장한다() {
        let (dir, arc, dest) = setup("rename");
        run(&arc, &dest, OverwriteMode::Rename, &[]);
        // 기존 파일 보존 확인
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "옛 내용");
        // 새 파일 = a (2).txt(확장자 보존)
        let renamed = dest.join("a (2).txt");
        assert!(renamed.exists(), "이름 변경 파일이 없다: {:?}", fs::read_dir(&dest).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "새 내용");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn 파일별_선택이_기본정책보다_우선한다() {
        // 기본 = 덮어쓰기, a.txt 만 건너뛰기 지정 시 기존 파일 보존
        let (dir, arc, dest) = setup("per");
        run(&arc, &dest, OverwriteMode::Overwrite, &[("a.txt", OverwriteMode::Skip)]);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "옛 내용");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn 유일한_이름_생성_규칙() {
        let dir = std::env::temp_dir().join(format!("zipmania_uq_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // 없는 경로는 그대로
        assert_eq!(crate::formats::unique_path(&dir.join("x.txt")), dir.join("x.txt"));
        fs::write(dir.join("x.txt"), "1").unwrap();
        assert_eq!(crate::formats::unique_path(&dir.join("x.txt")), dir.join("x (2).txt"));
        fs::write(dir.join("x (2).txt"), "2").unwrap();
        assert_eq!(crate::formats::unique_path(&dir.join("x.txt")), dir.join("x (3).txt"));
        // 확장자 없는 파일
        fs::write(dir.join("y"), "1").unwrap();
        assert_eq!(crate::formats::unique_path(&dir.join("y")), dir.join("y (2)"));
        let _ = fs::remove_dir_all(&dir);
    }
}

mod zip_slip_tests {
    use super::*;
    use std::fs;

    /// 범용 플래그 비트 11 = 이름 UTF-8. 없으면 7z 가 CP949 로 읽는다
    const UTF8_FLAG: u16 = 0x0800;

    /// 저장(무압축) zip 바이트 생성
    fn make_store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();

        for (name, data) in entries {
            let mut crc = crate::crc32::Crc32::new();
            crc.update(data);
            let crc = crc.finalize();
            let n = name.as_bytes();
            let offset = out.len() as u32;

            // 로컬 파일 헤더
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&10u16.to_le_bytes()); // 필요 버전
            out.extend_from_slice(&UTF8_FLAG.to_le_bytes()); // 플래그: 이름은 UTF-8
            out.extend_from_slice(&0u16.to_le_bytes()); // 방식: 저장
            out.extend_from_slice(&0u16.to_le_bytes()); // 시각
            out.extend_from_slice(&0u16.to_le_bytes()); // 날짜
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(n.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // 추가 필드 길이
            out.extend_from_slice(n);
            out.extend_from_slice(data);

            // 중앙 디렉터리 항목
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes()); // 만든 버전
            central.extend_from_slice(&10u16.to_le_bytes());
            central.extend_from_slice(&UTF8_FLAG.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(n.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // 추가 필드
            central.extend_from_slice(&0u16.to_le_bytes()); // 주석
            central.extend_from_slice(&0u16.to_le_bytes()); // 디스크 번호
            central.extend_from_slice(&0u16.to_le_bytes()); // 내부 속성
            central.extend_from_slice(&0u32.to_le_bytes()); // 외부 속성
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(n);
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        // 중앙 디렉터리 끝 레코드
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    /// 악성 이름 zip 해제 시 out/ 밖 산출물 없음
    #[test]
    fn 대상_폴더_밖으로_쓰지_않는다() {
        let dir = std::env::temp_dir().join(format!("zipmania_slip_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = dir.join("out");
        let sentinel = dir.join("탈출.txt"); // out 의 형제 — 여기 생기면 실패
        fs::create_dir_all(&out).unwrap();

        // .. 탈출, 깊은 .., 절대경로, 드라이브 접두사, 그리고 정상 항목 하나
        let evil = make_store_zip(&[
            ("../탈출.txt", b"evil" as &[u8]),
            ("a/b/../../../탈출.txt", b"evil"),
            (r"..\탈출.txt", b"evil"),
            ("/탈출.txt", b"evil"),
            ("C:/탈출.txt", b"evil"),
            (r"C:\탈출.txt", b"evil"),
            ("정상.txt", b"ok"),
        ]);
        let arc = dir.join("evil.zip");
        fs::write(&arc, &evil).unwrap();

        let opts = ExtractOptions {
            archive: arc.to_str().unwrap().to_string(),
            dest: out.to_str().unwrap().to_string(),
            keep_paths: true,
            overwrite: OverwriteMode::Overwrite,
            password: None,
            selected: Vec::new(),
            decisions: Default::default(),
        };
        let mut prog = |_p: Progress| {};
        let r = Routed::new().extract(&opts, &mut prog, Arc::new(AtomicBool::new(false)));
        assert!(!sentinel.exists(), "해제 폴더 밖에 파일이 생겼다: {}", sentinel.display());
        assert!(!Path::new(r"C:\탈출.txt").exists(), "드라이브 루트에 파일이 생겼다");
        // 정상 항목은 그대로 해제(방어가 전체를 죽이면 안 됨)
        assert_eq!(
            fs::read_to_string(out.join("정상.txt")).unwrap(),
            "ok",
            "정상 항목이 풀리지 않았다"
        );
        // 절대경로, 드라이브 접두사 = 거부 아닌 상대화, 대상 폴더 안이면 안전
        assert!(out.join("탈출.txt").is_file(), "절대경로 항목이 대상 폴더 안에 풀리지 않았다");
        // .. 항목 3개 건너뜀 → 빠진 항목 있음 → warning
        match r {
            ExtractResult::Done { status, missing, .. } => {
                assert_eq!(status, "warning", "빠진 항목이 있는데 ok 로 보고한다: {missing:?}");
                assert_eq!(
                    missing.iter().filter(|m| m.reason == MissingReason::UnsafePath).count(),
                    3,
                    "건너뛴 항목을 알리지 않는다: {missing:?}"
                );
            }
            ExtractResult::Failed(e) => panic!("해제가 실패했다: {}", e.message),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    /// 경로 무시(평면) 해제도 파일명만 남겨 폴더 밖 이탈 없음
    #[test]
    fn 평면_해제도_안전하다() {
        let dir = std::env::temp_dir().join(format!("zipmania_slipflat_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();

        let evil = make_store_zip(&[("../../탈출.txt", b"evil" as &[u8]), ("..", b"evil")]);
        let arc = dir.join("evil.zip");
        fs::write(&arc, &evil).unwrap();

        let opts = ExtractOptions {
            archive: arc.to_str().unwrap().to_string(),
            dest: out.to_str().unwrap().to_string(),
            keep_paths: false,
            overwrite: OverwriteMode::Overwrite,
            password: None,
            selected: Vec::new(),
            decisions: Default::default(),
        };
        let mut prog = |_p: Progress| {};
        let _ = Routed::new().extract(&opts, &mut prog, Arc::new(AtomicBool::new(false)));

        assert!(!dir.join("탈출.txt").exists(), "해제 폴더 밖에 파일이 생겼다");
        assert!(out.join("탈출.txt").is_file(), "평면 해제 결과가 없다");

        let _ = fs::remove_dir_all(&dir);
    }
}

mod bomb_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    /// 상한 초과 항목을 메모리로 읽으면 오류
    #[test]
    fn 메모리_읽기는_상한을_넘지_않는다() {
        let cap = crate::formats::MAX_MEMORY_ENTRY_BYTES;
        let dir = std::env::temp_dir().join(format!("zipmania_bomb_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 0 으로 채운 큰 파일 = 극단적 압축률(디스크에는 몇 KB)
        let big = dir.join("bomb.bin");
        let zero = vec![0u8; 8 * 1024 * 1024];
        {
            use std::io::Write;
            let mut f = fs::File::create(&big).unwrap();
            for _ in 0..(cap / (8 * 1024 * 1024) + 4) {
                f.write_all(&zero).unwrap();
            }
        }
        let arc = dir.join("bomb.zip");
        let o = Command::new(crate::backend::seven_cli::exe())
            .current_dir(&dir)
            .args(["a", "-y", "-tzip", "-mx=9", "bomb.zip", "bomb.bin"])
            .output()
            .expect("7z.exe 실행 실패");
        assert!(o.status.success(), "픽스처 생성 실패");
        let _ = fs::remove_file(&big); // 원본 불필요(용량 회수)

        let sz = Routed::new();
        let r = sz.read_entry_to_memory(arc.to_str().unwrap(), "bomb.bin", None);
        assert!(
            r.is_err(),
            "상한({cap} 바이트)을 넘는데 메모리로 다 읽었다: {:?} 바이트",
            r.map(|v| v.len())
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
